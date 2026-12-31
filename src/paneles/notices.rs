//! Las notificaciones de Windows, por la vía que documenta: `UserNotificationListener`.
//!
//! Las lee y las cierra el ayudante, así no se queda nada de ellas en la barra al cerrar el
//! panel. Su contenido solo está en memoria mientras se ve: no se guarda ni se registra.

use windows::core::Result;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{NotificationKinds, UserNotification};

use crate::sistema::helper;

/// Un texto más largo no cabe en el panel.
const MAX_TEXT: usize = 400;

#[derive(Clone, PartialEq, Default)]
pub struct Notice {
    pub id: u32,
    /// Identidad de la aplicación que avisa, y su nombre.
    pub aumid: String,
    pub app: String,
    pub title: String,
    pub body: String,
    /// Segundos desde 1970.
    pub at: i64,
}

/// `None` si Windows no deja leerlas o el ayudante ha fallado.
#[cfg(not(feature = "prueba"))]
pub fn list() -> Option<Vec<Notice>> {
    parse(&helper::ask(&["--avisos".into(), "lista".into()])?)
}

/// Cuántas hay, sin traer ninguna.
#[cfg(not(feature = "prueba"))]
pub fn count() -> Option<usize> {
    let bytes = helper::ask(&["--avisos".into(), "cuenta".into()])?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
}

#[cfg(not(feature = "prueba"))]
pub fn close(ids: &[u32]) {
    let mut args = vec!["--avisos".to_string(), "cierra".into()];
    args.extend(ids.iter().map(u32::to_string));
    helper::ask(&args);
}

#[cfg(feature = "prueba")]
mod invented {
    use super::Notice;
    use std::sync::Mutex;

    static CLOSED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

    /// Con `BETTERTASK_AVISOS=no` finge que no hay permiso; con un número, tantas como diga.
    pub fn list() -> Option<Vec<Notice>> {
        let asked = std::env::var("BETTERTASK_AVISOS").unwrap_or_default();
        if asked == "no" {
            return None;
        }
        let now = super::now();
        let all = [
            ("Correo de ejemplo", "calc", "Reunión movida al jueves", "La sala cambia: ahora es la 2. Si no te viene bien la hora nueva, contesta a este mensaje y buscamos otra.", 120),
            ("Correo de ejemplo", "calc", "Factura de prueba n.º 0001", "Ya puedes descargarla.", 3_000),
            ("Correo de ejemplo", "calc", "Boletín inventado", "Lo que ha pasado esta semana en un sitio que no existe.", 9_000),
            ("Chat inventado", "notepad", "Persona ficticia", "¿Probamos el panel nuevo esta tarde?", 600),
            ("Copias de prueba", "charmap", "Copia terminada", "", 90_000),
        ];
        let count = asked.parse().unwrap_or(all.len());
        let made = (0..count).map(|i| {
            let (app, exe, title, body, ago) = all[i % all.len()];
            let (id, more) = (i as u32 + 1, (i / all.len()) as i64 * 7_200);
            let title = if more > 0 { format!("{title} ({})", i / all.len() + 1) } else { title.into() };
            Notice { id, aumid: format!(r"C:\Windows\System32\{exe}.exe"), app: app.into(), title, body: body.into(), at: now - ago - more }
        });
        let closed = CLOSED.lock().map(|c| c.clone()).unwrap_or_default();
        Some(super::sorted(made.filter(|n| !closed.contains(&n.id)).collect()))
    }

    pub fn close(ids: &[u32]) {
        crate::barra::app::note(&format!("cerrar avisos {ids:?}"));
        if let Ok(mut closed) = CLOSED.lock() {
            closed.extend(ids);
        }
    }

    pub fn count() -> Option<usize> {
        list().map(|l| l.len())
    }
}

#[cfg(feature = "prueba")]
pub use invented::{close, count, list};

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// «ahora», «5 min», «3 h», «2 d».
pub fn ago(at: i64, now: i64) -> String {
    match (now - at).max(0) {
        s if s < 60 => "ahora".into(),
        s if s < 3_600 => format!("{} min", s / 60),
        s if s < 86_400 => format!("{} h", s / 3_600),
        s => format!("{} d", s / 86_400),
    }
}

/// Las recientes primero.
fn sorted(mut list: Vec<Notice>) -> Vec<Notice> {
    list.sort_by_key(|n| std::cmp::Reverse((n.at, n.id)));
    list
}

/// Agrupadas por aplicación; delante, la que ha avisado la última.
pub fn groups(list: &[Notice]) -> Vec<Vec<&Notice>> {
    let mut out: Vec<Vec<&Notice>> = Vec::new();
    for n in list {
        match out.iter_mut().find(|g| g[0].aumid == n.aumid && g[0].app == n.app) {
            Some(group) => group.push(n),
            None => out.push(vec![n]),
        }
    }
    out
}

/// El ayudante.
pub fn serve(args: &[String]) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let done = match args.first().map(String::as_str) {
        Some("lista") => read().map(|list| helper::answer(&write(&list))),
        Some("cuenta") => every().map(|(_, all)| helper::answer(&(all.len() as u32).to_le_bytes())),
        Some("cierra") => remove(&args[1..]),
        _ => Ok(()),
    };
    if done.is_err() {
        std::process::exit(1);
    }
}

fn every() -> Result<(UserNotificationListener, Vec<UserNotification>)> {
    let listener = UserNotificationListener::Current()?;
    // Solo se mira: pedir el permiso abriría una pregunta de Windows sin venir a cuento
    if listener.GetAccessStatus()? != UserNotificationListenerAccessStatus::Allowed {
        return Err(windows::Win32::Foundation::E_ACCESSDENIED.into());
    }
    let list = listener.GetNotificationsAsync(NotificationKinds::Toast)?.join()?;
    Ok((listener, list.into_iter().collect()))
}

fn read() -> Result<Vec<Notice>> {
    let list = every()?.1;
    Ok(sorted(list.iter().filter_map(|n| one(n).ok()).collect()))
}

fn one(from: &UserNotification) -> Result<Notice> {
    let info = from.AppInfo();
    let aumid = info.as_ref().ok().and_then(|i| i.AppUserModelId().ok()).unwrap_or_default().to_string();
    let app = info.as_ref().ok().and_then(|i| i.DisplayInfo().ok()?.DisplayName().ok()).unwrap_or_default().to_string();
    let mut texts = Vec::new();
    // Sin texto también cuenta: algunas solo llevan una imagen
    if let Ok(bindings) = from.Notification().and_then(|n| n.Visual()).and_then(|v| v.Bindings()) {
        for text in bindings.into_iter().next().and_then(|b| b.GetTextElements().ok()).into_iter().flatten() {
            let line: String = text.Text().unwrap_or_default().to_string().split_whitespace().collect::<Vec<_>>().join(" ");
            if !line.is_empty() {
                texts.push(line.chars().take(MAX_TEXT).collect::<String>());
            }
        }
    }
    let title = if texts.is_empty() { String::new() } else { texts.remove(0) };
    const FROM_1601: i64 = 11_644_473_600;
    let at = from.CreationTime().map_or(0, |t| t.UniversalTime / 10_000_000 - FROM_1601);
    let app = if app.is_empty() { "Otra aplicación".into() } else { app };
    Ok(Notice { id: from.Id()?, aumid, app, title, body: texts.join(" · "), at })
}

fn remove(ids: &[String]) -> Result<()> {
    let listener = UserNotificationListener::Current()?;
    for id in ids.iter().filter_map(|i| i.parse().ok()) {
        // Puede haberla cerrado ya la persona
        let _ = listener.RemoveNotification(id);
    }
    Ok(())
}

fn write(list: &[Notice]) -> Vec<u8> {
    let mut out = (list.len() as u32).to_le_bytes().to_vec();
    for n in list {
        out.extend(n.id.to_le_bytes());
        out.extend(n.at.to_le_bytes());
        for text in [&n.aumid, &n.app, &n.title, &n.body] {
            out.extend((text.len() as u32).to_le_bytes());
            out.extend(text.as_bytes());
        }
    }
    out
}

#[cfg_attr(feature = "prueba", allow(dead_code))]
fn parse(mut data: &[u8]) -> Option<Vec<Notice>> {
    fn take<'a>(data: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let (head, rest) = data.split_at_checked(n)?;
        *data = rest;
        Some(head)
    }
    let number = |data: &mut &[u8]| Some(u32::from_le_bytes(take(data, 4)?.try_into().ok()?));
    let count = number(&mut data)?;
    let list = (0..count)
        .map(|_| {
            let id = number(&mut data)?;
            let at = i64::from_le_bytes(take(&mut data, 8)?.try_into().ok()?);
            let mut text = || {
                let len = number(&mut data)? as usize;
                String::from_utf8(take(&mut data, len)?.to_vec()).ok()
            };
            Some(Notice { id, at, aumid: text()?, app: text()?, title: text()?, body: text()? })
        })
        .collect::<Option<Vec<_>>>()?;
    data.is_empty().then_some(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: u32, app: &str, at: i64) -> Notice {
        Notice { id, aumid: app.to_lowercase(), app: app.into(), title: format!("título {id}"), body: "ñ €".into(), at }
    }

    #[test]
    fn notices_survive_the_trip_and_broken_data_is_refused() {
        let list = vec![n(1, "Uno", 5), n(2, "Dos", -3)];
        let bytes = write(&list);
        assert!(parse(&bytes).as_ref() == Some(&list));
        assert!(parse(&write(&[])).is_some_and(|l| l.is_empty()));
        for cut in 0..bytes.len() {
            assert!(parse(&bytes[..cut]).is_none());
        }
        let mut huge = bytes.clone();
        huge[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&huge).is_none());
    }

    #[test]
    fn grouped_by_app_with_the_latest_first() {
        let list = sorted(vec![n(1, "Uno", 10), n(2, "Dos", 30), n(3, "Uno", 20), n(4, "Tres", 5)]);
        let ids: Vec<Vec<u32>> = groups(&list).iter().map(|g| g.iter().map(|n| n.id).collect()).collect();
        assert_eq!(ids, [vec![2], vec![3, 1], vec![4]]);
    }

    #[test]
    fn time_is_told_in_few_letters() {
        let all = [0, 59, 60, 3_599, 3_600, 86_399, 172_800, -50].map(|s| ago(1_000_000 - s, 1_000_000));
        assert_eq!(all, ["ahora", "ahora", "1 min", "59 min", "1 h", "23 h", "2 d", "ahora"]);
    }

    /// Solo dice cuántas hay: `cargo test cuenta_de_verdad -- --ignored --nocapture`.
    #[test]
    #[ignore = "lee las notificaciones de este PC, sin enseñarlas"]
    fn cuenta_de_verdad() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        match read() {
            Ok(list) => {
                let back = parse(&write(&list)).unwrap();
                let titled = list.iter().filter(|n| !n.title.is_empty()).count();
                let named = list.iter().filter(|n| !n.aumid.is_empty()).count();
                println!("hay {}, con título {titled}, con aplicación {named}, ida y vuelta {}", list.len(), back == list);
            }
            Err(e) => println!("no se dejan leer: {e}"),
        }
    }
}
