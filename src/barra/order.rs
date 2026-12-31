//! Orden elegido arrastrando iconos. Se guarda junto al .exe y solo afecta a esta
//! barra: los anclados de Windows no se tocan.

use crate::comun::util::beside_exe;
use crate::barra::winlist::AppKey;

const FILE: &str = "BetterTask.orden";
/// Tope de lo que se recuerda de cada lista.
const LIMIT: usize = 300;

/// Lee las dos listas: aplicaciones de la barra e iconos en segundo plano.
pub fn load() -> (Vec<AppKey>, Vec<String>) {
    parse(&beside_exe(FILE).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default())
}

fn parse(text: &str) -> (Vec<AppKey>, Vec<String>) {
    let (mut apps, mut tray) = (Vec::new(), Vec::new());
    for (kind, value) in text.lines().filter_map(|l| l.split_once('=')) {
        match kind {
            "app" => {
                // `|` no puede formar parte de una ruta
                if let Some((aumid, exe)) = value.split_once('|') {
                    apps.push(AppKey { aumid: aumid.into(), exe: exe.into() });
                }
            }
            "bandeja" => tray.push(value.to_string()),
            _ => {}
        }
    }
    apps.truncate(LIMIT);
    tray.truncate(LIMIT);
    (apps, tray)
}

fn text(apps: &[AppKey], tray: &[String]) -> String {
    let mut out = String::new();
    for key in apps.iter().take(LIMIT) {
        out += &format!("app={}|{}\n", key.aumid, key.exe);
    }
    for id in tray.iter().take(LIMIT) {
        out += &format!("bandeja={id}\n");
    }
    out
}

pub fn save(apps: &[AppKey], tray: &[String]) {
    if let Some(path) = beside_exe(FILE) {
        let _ = std::fs::write(path, text(apps, tray));
    }
}

/// Puesto guardado; lo que no se conoce va al final.
pub fn rank<T>(order: &[T], item: &T, same: impl Fn(&T, &T) -> bool) -> usize {
    order.iter().position(|o| same(o, item)).unwrap_or(usize::MAX)
}

/// Junta el orden guardado con el que se ve ahora. Lo que no está a la vista conserva
/// su sitio; lo visible se reparte los huecos que ya tenía, en el orden nuevo.
pub fn merge<T: Clone>(old: &[T], now: &[T], same: impl Fn(&T, &T) -> bool) -> Vec<T> {
    let mut result = old.to_vec();
    let known = |list: &[T], item: &T| list.iter().any(|o| same(o, item));
    let mut places = old.iter().enumerate().filter(|(_, o)| known(now, o)).map(|(i, _)| i);
    let mut placed: Vec<T> = Vec::new();
    for item in now.iter().filter(|n| known(old, n)) {
        if let Some(i) = places.next() {
            result[i] = item.clone();
            placed.push(item.clone());
        }
    }
    let mut after = 0;
    for item in now {
        match result.iter().position(|r| same(r, item)) {
            Some(i) => after = i + 1,
            None => {
                result.insert(after, item.clone());
                after += 1;
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn join(old: &str, now: &str) -> String {
        let list = |s: &str| s.chars().collect::<Vec<_>>();
        merge(&list(old), &list(now), |a, b| a == b).into_iter().collect()
    }

    #[test]
    fn closed_apps_keep_their_place() {
        assert_eq!(join("", "abc"), "abc");
        assert_eq!(join("abc", "cab"), "cab");
        // x está cerrada: sigue la segunda
        assert_eq!(join("axbc", "cba"), "cxba");
        assert_eq!(join("abc", "abdc"), "abdc");
        assert_eq!(join("ab", "zab"), "zab");
    }

    #[test]
    fn new_items_go_last() {
        let order = ["a", "b"];
        let mut now = ["n", "b", "a", "m"];
        now.sort_by_key(|i| rank(&order, i, |a, b| a == b));
        assert_eq!(now, ["a", "b", "n", "m"]);
    }

    #[test]
    fn the_file_survives_a_round_trip() {
        let apps = vec![
            AppKey { aumid: "Discord".into(), exe: r"C:\a b\c=d.exe".into() },
            AppKey { aumid: String::new(), exe: r"C:\x.exe".into() },
        ];
        let tray = vec!["spotify.exe:0".to_string(), "{00ff}".to_string()];
        assert_eq!(parse(&text(&apps, &tray)), (apps, tray));
        assert_eq!(parse("basura\napp=sin barra\n=\n"), (vec![], vec![]));
    }
}
