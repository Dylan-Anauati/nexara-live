//! Voz a texto en este equipo con whisper.cpp. Sólo en Windows de 64 bits y con
//! un procesador con AVX2 (de 2013 en adelante): en los demás, [`supported`]
//! dice que no.

/// Muestras por segundo que espera [`Whisper::listen`].
pub const RATE: usize = 16_000;

#[cfg(all(windows, target_arch = "x86_64"))]
mod imp {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::ptr::NonNull;

    unsafe extern "C" {
        fn nexara_whisper_open(data: *const c_void, size: usize) -> *mut c_void;
        fn nexara_whisper_close(ctx: *mut c_void);
        #[allow(clippy::too_many_arguments)]
        fn nexara_whisper_listen(
            ctx: *mut c_void,
            samples: *const f32,
            count: c_int,
            language: *const c_char,
            threads: c_int,
            silence: *mut f32,
            out: *mut c_char,
            room: c_int,
        ) -> c_int;
    }

    pub fn supported() -> bool {
        is_x86_feature_detected!("avx2")
            && is_x86_feature_detected!("fma")
            && is_x86_feature_detected!("f16c")
            && is_x86_feature_detected!("bmi2")
    }

    /// Un modelo abierto. Se usa desde un hilo cada vez.
    pub struct Whisper(NonNull<c_void>);

    // SAFETY: whisper.cpp no ata el contexto al hilo que lo creó, y `listen`
    // pide `&mut`: nunca hay dos a la vez.
    unsafe impl Send for Whisper {}

    impl Whisper {
        /// `model`: un archivo ggml de whisper.cpp ya comprobado.
        pub fn open(model: &[u8]) -> Option<Self> {
            if !supported() || model.is_empty() {
                return None;
            }
            // SAFETY: el modelo se copia al abrirlo; no guarda el puntero.
            let ctx = unsafe { nexara_whisper_open(model.as_ptr().cast(), model.len()) };
            NonNull::new(ctx).map(Self)
        }

        /// Lo que se dice en `samples` (mono, a [`super::RATE`]) y lo probable
        /// que es que nadie hable.
        pub fn listen(&mut self, samples: &[f32], language: &str, threads: usize) -> Option<(String, f32)> {
            let language = CString::new(language).ok()?;
            let (mut out, mut silence) = (vec![0u8; 4096], 0f32);
            // SAFETY: los tamaños son los de los búferes, que viven toda la llamada.
            let written = unsafe {
                nexara_whisper_listen(
                    self.0.as_ptr(),
                    samples.as_ptr(),
                    samples.len().try_into().ok()?,
                    language.as_ptr(),
                    threads.clamp(1, 16) as c_int,
                    &mut silence,
                    out.as_mut_ptr().cast(),
                    out.len() as c_int,
                )
            };
            if written < 0 {
                return None;
            }
            let text = CStr::from_bytes_until_nul(&out).ok()?.to_string_lossy().trim().to_string();
            Some((text, silence))
        }
    }

    impl Drop for Whisper {
        fn drop(&mut self) {
            // SAFETY: es nuestro y no se usa más.
            unsafe { nexara_whisper_close(self.0.as_ptr()) }
        }
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
mod imp {
    pub fn supported() -> bool {
        false
    }

    pub struct Whisper;

    impl Whisper {
        pub fn open(_: &[u8]) -> Option<Self> {
            None
        }

        pub fn listen(&mut self, _: &[f32], _: &str, _: usize) -> Option<(String, f32)> {
            None
        }
    }
}

pub use imp::{Whisper, supported};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rubbish_is_not_a_model() {
        assert!(Whisper::open(b"").is_none());
        assert!(Whisper::open(&[7; 4096]).is_none());
    }

    /// `WHISPER_MODEL` y `WHISPER_AUDIO` (f32, 16 kHz, mono).
    #[test]
    #[ignore = "necesita un modelo y una grabación"]
    fn writes_what_it_hears() {
        let read = |name: &str| std::fs::read(std::env::var(name).unwrap()).unwrap();
        let audio: Vec<f32> = read("WHISPER_AUDIO").as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let mut whisper = Whisper::open(&read("WHISPER_MODEL")).unwrap();
        let start = std::time::Instant::now();
        let (text, silence) = whisper.listen(&audio, "es", 2).unwrap();
        println!("{:?} · {silence} · {text}", start.elapsed());
        assert!(text.contains("otra ronda"), "{text}");
        let (text, silence) = whisper.listen(&vec![0.0; RATE * 2], "es", 2).unwrap();
        println!("silencio: {silence} · {text}");
    }
}
