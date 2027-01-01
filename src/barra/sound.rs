//! Volumen general, para el dibujo del icono de sonido de la barra. Windows avisa de cada
//! cambio: no se pregunta cada cierto tiempo.

/// Dibujo del altavoz según el volumen, de 0 a 1, y si está en silencio. Sin salida de audio, o
/// si no se sabe, el de silencio: no se enseña un volumen que no hay.
pub fn glyph(level: Option<(f32, bool)>) -> &'static str {
    let (level, muted) = level.unwrap_or((0.0, true));
    match level {
        _ if muted => "\u{E74F}",
        v if v < 0.01 => "\u{E992}",
        v if v < 0.34 => "\u{E993}",
        v if v < 0.67 => "\u{E994}",
        _ => "\u{E995}",
    }
}

pub use real::Ear;

#[cfg(not(feature = "prueba"))]
mod real {
    use windows::core::{implement, Result, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM};
    use windows::Win32::Media::Audio::Endpoints::*;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

    /// Lo llaman hilos de Windows: solo manda un mensaje. `WPARAM` vale 1 si ha cambiado la salida.
    #[implement(IAudioEndpointVolumeCallback, IMMNotificationClient)]
    struct Teller {
        to: isize,
        message: u32,
    }

    impl Teller {
        fn tell(&self, other: bool) {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.to as *mut _)), self.message, WPARAM(other as usize), LPARAM(0));
            }
        }
    }

    impl IAudioEndpointVolumeCallback_Impl for Teller_Impl {
        fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
            self.tell(false);
            Ok(())
        }
    }

    impl IMMNotificationClient_Impl for Teller_Impl {
        fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
            self.tell(true);
            Ok(())
        }
        fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
            if flow == eRender && role == eConsole {
                self.tell(true);
            }
            Ok(())
        }
        fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
            Ok(())
        }
    }

    /// Mientras existe, los cambios de volumen llegan a la ventana.
    pub struct Ear {
        devices: IMMDeviceEnumerator,
        client: IMMNotificationClient,
        teller: IAudioEndpointVolumeCallback,
        output: Option<IAudioEndpointVolume>,
    }

    impl Ear {
        pub fn new(to: HWND, message: u32) -> Option<Self> {
            unsafe {
                let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
                let to = to.0 as isize;
                let client: IMMNotificationClient = Teller { to, message }.into();
                let teller: IAudioEndpointVolumeCallback = Teller { to, message }.into();
                devices.RegisterEndpointNotificationCallback(&client).ok()?;
                let mut ear = Self { devices, client, teller, output: None };
                ear.follow();
                Some(ear)
            }
        }

        /// Escucha la salida predeterminada de ahora.
        pub fn follow(&mut self) {
            self.leave();
            self.output = unsafe {
                self.devices.GetDefaultAudioEndpoint(eRender, eConsole).ok().and_then(|device| {
                    let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
                    volume.RegisterControlChangeNotify(&self.teller).ok()?;
                    Some(volume)
                })
            };
        }

        /// Volumen y silencio; nada sin ninguna salida o si no contesta.
        pub fn level(&self) -> Option<(f32, bool)> {
            let volume = self.output.as_ref()?;
            unsafe { Some((volume.GetMasterVolumeLevelScalar().ok()?, volume.GetMute().ok()?.as_bool())) }
        }

        fn leave(&mut self) {
            if let Some(volume) = self.output.take() {
                unsafe {
                    let _ = volume.UnregisterControlChangeNotify(&self.teller);
                }
            }
        }
    }

    impl Drop for Ear {
        fn drop(&mut self) {
            self.leave();
            unsafe {
                let _ = self.devices.UnregisterEndpointNotificationCallback(&self.client);
            }
        }
    }
}

/// En las pruebas no se mira el volumen de la persona.
#[cfg(feature = "prueba")]
mod real {
    use windows::Win32::Foundation::HWND;

    pub struct Ear;

    impl Ear {
        pub fn new(_: HWND, _: u32) -> Option<Self> {
            Some(Self)
        }

        pub fn follow(&mut self) {}

        pub fn level(&self) -> Option<(f32, bool)> {
            Some((0.42, false))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::glyph;

    #[test]
    fn the_speaker_follows_the_volume() {
        let all = [(0.0, false), (0.2, false), (0.5, false), (1.0, false), (1.0, true)].map(|l| glyph(Some(l)));
        assert_eq!(all, ["\u{E992}", "\u{E993}", "\u{E994}", "\u{E995}", "\u{E74F}"]);
        assert_eq!(glyph(None), "\u{E74F}");
    }
}
