//! Native `mq2raw`: subscribes to the topic `raw2mq` publishes WIN data on.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rumqttc::tokio_rustls::rustls::pki_types::pem::PemObject;
use rumqttc::tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rumqttc::tokio_rustls::rustls::{ClientConfig, RootCertStore};

use rumqttc::{
    AsyncClient, Event, MqttOptions, Packet, QoS, SubscribeReasonCode, TlsConfiguration, Transport,
};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use tokio::sync::mpsc;

use crate::log;

const RETRY: Duration = Duration::from_secs(5);
/// One message holds one second of every channel the sender merges, far above rumqttc's 10 KiB.
const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// The `mq2raw` table of a Receiver. The defaults are those of the C `mq2raw`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mq2rawConfig {
    pub host: String,
    pub port: Option<u16>,
    #[serde(default = "default_topic")]
    pub topic: String,
    #[serde(default)]
    pub qos: u8,
    pub client_id: Option<String>,
    pub username: Option<String>,
    #[serde(default, deserialize_with = "password")]
    pub password: Option<String>,
    pub ca_file: Option<PathBuf>,
    pub cert_file: Option<PathBuf>,
    pub key_file: Option<PathBuf>,
}

fn default_topic() -> String {
    "win/data".to_string()
}

/// serde's own type error quotes the value, which must not reach the log.
fn password<'de, D: Deserializer<'de>>(value: D) -> Result<Option<String>, D::Error> {
    String::deserialize(value)
        .map(Some)
        .map_err(|_| D::Error::custom("password must be a string"))
}

/// A validated subscription.
pub struct Subscription {
    options: MqttOptions,
    topic: String,
    qos: QoS,
}

impl std::fmt::Display for Subscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let scheme = match self.options.transport() {
            Transport::Tcp => "mqtt",
            _ => "mqtts",
        };
        let (host, port) = self.options.broker_address();
        write!(f, "{scheme}://{host}:{port} topic '{}'", self.topic)
    }
}

impl Mq2rawConfig {
    pub fn load(&self, root: &Path) -> Result<Subscription, String> {
        if self.host.trim().is_empty() {
            return Err("mq2raw.host must not be empty".into());
        }
        if self.port == Some(0) {
            return Err("mq2raw.port must be 1-65535".into());
        }
        if !rumqttc::valid_filter(&self.topic) {
            return Err(format!("mq2raw.topic '{}' is not valid", self.topic));
        }
        let qos = rumqttc::qos(self.qos).map_err(|_| "mq2raw.qos must be 0, 1 or 2")?;
        let client_id = self.client_id.as_deref().unwrap_or_default();
        if self.client_id.is_some() && client_id.trim().is_empty() {
            return Err("mq2raw.client_id must not be empty".into());
        }
        let default_port = if self.ca_file.is_some() { 8883 } else { 1883 };
        let mut options =
            MqttOptions::new(client_id, &self.host, self.port.unwrap_or(default_port));
        options
            .set_keep_alive(Duration::from_secs(60))
            .set_max_packet_size(MAX_MESSAGE_BYTES, MAX_MESSAGE_BYTES)
            // With a fixed ID the broker keeps QoS 1 and 2 messages while wincrust is away.
            .set_clean_session(client_id.is_empty());
        match (&self.username, &self.password) {
            (Some(user), password) => {
                options.set_credentials(user, password.as_deref().unwrap_or_default());
            }
            (None, Some(_)) => return Err("mq2raw.password needs mq2raw.username".into()),
            (None, None) => {}
        }

        let client_auth = match (&self.cert_file, &self.key_file) {
            (Some(cert), Some(key)) => Some((root.join(cert), root.join(key))),
            (None, None) => None,
            _ => return Err("mq2raw.cert_file and mq2raw.key_file must be set together".into()),
        };
        if let Some(ca) = &self.ca_file {
            let tls = tls_config(&root.join(ca), client_auth)?;
            options.set_transport(Transport::tls_with_config(TlsConfiguration::Rustls(
                Arc::new(tls),
            )));
        } else if client_auth.is_some() {
            return Err("mq2raw.cert_file needs mq2raw.ca_file, which turns TLS on".into());
        }
        Ok(Subscription {
            options,
            topic: self.topic.clone(),
            qos,
        })
    }
}

/// Parse the TLS files now, so a bad one stops the start instead of failing every connection.
/// Accepts what rumqttc's `TlsConfiguration::Simple` does. Errors never quote the files.
fn tls_config(ca: &Path, client: Option<(PathBuf, PathBuf)>) -> Result<ClientConfig, String> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(certificates(ca)?);
    if roots.is_empty() {
        return Err(format!("{}: no usable CA certificate", ca.display()));
    }
    // Deprecated in favour of naming a provider; keep picking `ring` from the crate features,
    // as rumqttc does. Its `default_provider` is deprecated too.
    #[allow(deprecated)]
    let builder = ClientConfig::builder().with_root_certificates(roots);
    let Some((cert, key)) = client else {
        return Ok(builder.with_no_client_auth());
    };
    let chain = certificates(&cert)?;
    if chain.is_empty() {
        return Err(format!("{}: no client certificate", cert.display()));
    }
    let der = PrivateKeyDer::from_pem_slice(&read(&key)?)
        .map_err(|_| format!("{}: no usable private key", key.display()))?;
    builder
        .with_client_auth_cert(chain, der)
        .map_err(|e| format!("{} with {}: {e}", cert.display(), key.display()))
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>, String> {
    CertificateDer::pem_slice_iter(&read(path)?)
        .collect::<Result<_, _>>()
        .map_err(|_| format!("{}: not valid PEM", path.display()))
}

/// Hand every message to the engine until it stops, reconnecting for as long as that takes.
pub async fn subscribe(receiver: String, sub: Subscription, tx: mpsc::Sender<Vec<u8>>) {
    let warn = |msg: String| log("WARN", &format!("receiver '{receiver}': {msg}"));
    let target = sub.to_string();
    let (client, mut events) = AsyncClient::new(sub.options, 8);
    let mut last_error = None;
    loop {
        let event = tokio::select! {
            () = tx.closed() => return,
            event = events.poll() => event,
        };
        match event {
            // A broker forgets a clean session's subscription, so ask again on every connection.
            Ok(Event::Incoming(Packet::ConnAck(_))) => {
                if let Err(e) = client.try_subscribe(&sub.topic, sub.qos) {
                    warn(format!("cannot subscribe to {target}: {e}"));
                }
            }
            Ok(Event::Incoming(Packet::SubAck(ack))) => {
                if ack.return_codes.contains(&SubscribeReasonCode::Failure) {
                    warn(format!(
                        "broker refused the subscription to {target}; \
                         check its access rules, then restart wincrust"
                    ));
                } else {
                    last_error = None;
                    log(
                        "INFO",
                        &format!("receiver '{receiver}': subscribed to {target}"),
                    );
                }
            }
            Ok(Event::Incoming(Packet::Publish(message))) => {
                if tx.send(message.payload.to_vec()).await.is_err() {
                    return;
                }
            }
            Ok(_) => {}
            Err(e) => {
                let error = e.to_string();
                if last_error.as_ref() != Some(&error) {
                    warn(format!("no connection to {target} ({error}); retrying"));
                    last_error = Some(error);
                }
                tokio::select! {
                    () = tx.closed() => return,
                    () = tokio::time::sleep(RETRY) => {}
                }
            }
        }
    }
}
