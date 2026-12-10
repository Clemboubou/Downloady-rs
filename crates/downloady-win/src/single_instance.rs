//! Instance unique : la première ouvre un tube nommé, les suivantes lui
//! transmettent leurs arguments (lien `downloady://`) puis se ferment.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

fn pipe_name() -> String {
    let user: String = std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!(r"\\.\pipe\downloady-rs-{user}")
}

pub enum Claim {
    /// Première instance : les arguments des suivantes arrivent ici.
    Primary(mpsc::UnboundedReceiver<Vec<String>>),
    /// Une instance tourne déjà et a reçu nos arguments.
    Forwarded,
}

/// À appeler dans un runtime tokio.
#[cfg(windows)]
pub async fn claim(args: &[String]) -> Claim {
    use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
    let name = pipe_name();
    match ServerOptions::new().first_pipe_instance(true).create(&name) {
        Ok(first) => {
            let (tx, rx) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                let mut server = first;
                loop {
                    if server.connect().await.is_err() {
                        break;
                    }
                    let Ok(next) = ServerOptions::new().create(&name) else { break };
                    let mut conn = std::mem::replace(&mut server, next);
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), (&mut conn).take(64 * 1024).read_to_end(&mut buf)).await;
                        if let Ok(args) = serde_json::from_slice::<Vec<String>>(&buf) {
                            let _ = tx.send(args);
                        }
                    });
                }
            });
            Claim::Primary(rx)
        }
        Err(_) => {
            for _ in 0..20 {
                if let Ok(mut c) = ClientOptions::new().open(&name) {
                    let data = serde_json::to_vec(args).unwrap_or_default();
                    let _ = c.write_all(&data).await;
                    let _ = c.shutdown().await;
                    return Claim::Forwarded;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            // Tube introuvable : mieux vaut une seconde fenêtre que rien.
            let (_tx, rx) = mpsc::unbounded_channel();
            Claim::Primary(rx)
        }
    }
}

#[cfg(not(windows))]
pub async fn claim(_args: &[String]) -> Claim {
    let (_tx, rx) = mpsc::unbounded_channel();
    Claim::Primary(rx)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn transmission() {
        std::env::set_var("USERNAME", "testsingleinstance");
        let Claim::Primary(mut rx) = claim(&[]).await else { panic!("première instance attendue") };
        let args = vec!["x.exe".to_string(), "downloady://process?url=https://a.b".to_string()];
        assert!(matches!(claim(&args).await, Claim::Forwarded));
        let recu = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
        assert_eq!(recu, args);
    }
}
