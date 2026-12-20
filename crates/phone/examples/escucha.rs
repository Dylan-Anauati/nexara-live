//! Recibe del celular y cuenta lo que llega: para probar a mano.
//! cargo run -p nexara-phone --example escucha -- PUERTO CLAVE [SALIDA]
use phone_camera::receiver::{Event, Passwords, Receiver};
use phone_camera::ts::Unit;
use std::io::Write as _;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (tx, rx) = mpsc::channel();
    let at = ([0, 0, 0, 0], args[1].parse().unwrap()).into();
    let _receiver =
        Receiver::start(at, Passwords { ours: args[2].clone(), others: args[2].clone() }, Duration::from_millis(250), Box::new(move |e| drop(tx.send(e)))).unwrap();
    println!("Listo");
    let mut files = args.get(3).map(|out| ["h264", "aac"].map(|x| std::fs::File::create(format!("{out}.{x}")).unwrap()));
    let (mut image, mut sound, mut bytes, mut last, mut pts) = (0, 0, 0, Instant::now(), [0u64; 2]);
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Unit(unit)) => {
                let (i, data, at) = match unit {
                    Unit::Video { pts, data } => (0, data, pts),
                    Unit::Audio { pts, data } => (1, data, pts),
                };
                if i == 0 { image += 1 } else { sound += 1 }
                (bytes, pts[i]) = (bytes + data.len(), at);
                if let Some(f) = &mut files {
                    let _ = f[i].write_all(&data);
                }
            }
            Ok(Event::Connected(_)) => println!("Conectado"),
            Ok(Event::Lost) => println!("Perdido"),
            Ok(Event::Left) => println!("Se desconectó"),
            Err(_) => {}
        }
        if last.elapsed() > Duration::from_secs(5) {
            let apart = (pts[0] as i64 - pts[1] as i64) / 90;
            println!("imagen {image} sonido {sound} en 5 s, {} kbps, separación {apart} ms", bytes * 8 / 5000);
            (image, sound, bytes, last) = (0, 0, 0, Instant::now());
        }
    }
}
