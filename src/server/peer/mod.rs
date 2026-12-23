use core::fmt;
use std::{str::FromStr, time::Duration};

use anyhow::Context;
use bitcode::{Decode, Encode, decode, encode};
use blake2::{Blake2b, Digest, digest::consts::U32};
use derive_more::{Display, Error, From};
use futures::{SinkExt, StreamExt};
use quinn::{Connection, RecvStream, SendStream, rustls::pki_types::CertificateDer};
use tokio::{io, spawn};
use tokio_util::{codec::LengthDelimitedCodec, sync::CancellationToken, time::FutureExt};
use tracing::{error, info, warn};

use crate::{
    common::shares::ShareName,
    server::{
        SERVER_CANCEL,
        state::{Peer, SharedState},
    },
};

pub mod call;

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Encode, Decode, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PeerId([u8; 32]);

impl PeerId {
    pub fn from_raw_pubkey(value: &[u8]) -> Self {
        let mut hasher = Blake2b::<U32>::new();
        hasher.update(value);
        let res = hasher.finalize();
        Self(res.into())
    }
}

impl FromStr for PeerId {
    type Err = PeerIdParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let raw = bs58::decode(s).into_vec().map_err(|_| PeerIdParseError)?;
        Ok(Self(raw.try_into().map_err(|_| PeerIdParseError)?))
    }
}

impl TryFrom<&CertificateDer<'_>> for PeerId {
    type Error = x509_parser::asn1_rs::Err<x509_parser::error::X509Error>;

    fn try_from(value: &CertificateDer<'_>) -> Result<Self, Self::Error> {
        let parsed_cert = x509_parser::parse_x509_certificate(value)?.1;
        Ok(PeerId::from_raw_pubkey(parsed_cert.public_key().raw))
    }
}

#[derive(Display, Debug, Error)]
#[display("Invalid peer ID")]
pub struct PeerIdParseError;

impl TryFrom<&quinn::Connection> for PeerId {
    type Error = PeerIdTryFromQuinnConnectionError;

    fn try_from(value: &quinn::Connection) -> Result<Self, Self::Error> {
        let ident = value
            .peer_identity()
            .ok_or(PeerIdTryFromQuinnConnectionError::NoValue)?;
        let chain = ident
            .downcast::<Vec<quinn::rustls::pki_types::CertificateDer>>()
            .map_err(|_| PeerIdTryFromQuinnConnectionError::DowncastError)?;
        debug_assert_eq!(
            chain.len(),
            1,
            "Peer should always send just their certificate"
        );
        Ok(PeerId::try_from(&chain[0])?)
    }
}

#[derive(Display, Debug, Error, From)]
pub enum PeerIdTryFromQuinnConnectionError {
    #[display("Peer sent no identity")]
    NoValue,
    #[display("Couldn't downcast the peer certificate")]
    DowncastError,
    InvalidCert(x509_parser::asn1_rs::Err<x509_parser::error::X509Error>),
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let base58 = bs58::encode(&self.0).into_string();
        match f.precision() {
            Some(precision) => write!(f, "{base58:.precision$}"),
            None => f.write_str(&base58),
        }
    }
}

pub async fn accept_peers(state: SharedState) {
    let endpoint = {
        let state = state.read().await;
        state.get_endpoint().clone()
    };
    while let Some(incoming) = endpoint.accept().await {
        let state = state.clone();
        spawn(async move {
            let conn = match incoming.into_future().timeout(HANDSHAKE_TIMEOUT).await {
                Ok(Ok(conn)) => conn,
                Ok(Err(error)) => {
                    info!(%error, "Failed to accept a peer");
                    return;
                }
                Err(error) => {
                    info!(%error);
                    return;
                }
            };

            let result = (|| {
                let peer_identity = conn.peer_identity().context("Peer gave no identity")?;
                let peer_cert: Box<Vec<CertificateDer>> = peer_identity
                    .downcast()
                    .map_err(|_| anyhow::anyhow!("Failed to downcast peer identity"))?;
                PeerId::try_from(peer_cert.first().context("Peer gave no certificate")?)
                    .context("Failed to get peer id from peer cert")
            })();

            let peer_id = match result {
                Ok(peer_id) => peer_id,
                Err(err) => {
                    info!(%err, "Failed to accept a peer");
                    return;
                }
            };

            let cancel_token = {
                let mut lock = state.write().await;
                let peer = Peer::new(conn.clone(), peer_id.clone());
                let cancel_token = peer.cancel_token.clone();
                lock.new_peer_connection(peer).unwrap();
                cancel_token
            };

            accept_peer_channels(conn, peer_id, state, cancel_token).await;
        });
    }

    if !SERVER_CANCEL.is_cancelled() {
        warn!("Main endpoint got closed prematurely. Daemon will stop accepting new peers");
    }
}

async fn accept_peer_channels(
    conn: Connection,
    peer_id: PeerId,
    state: SharedState,
    cancel_token: CancellationToken,
) {
    cancel_token
        .run_until_cancelled(async {
            loop {
                match conn.accept_bi().await {
                    Ok(channel) => {
                        spawn(handle_peer_channel(channel, peer_id.clone(), state.clone()));
                    }
                    Err(err) => {
                        error!(%err, "Error while accepting a peer channel");
                        cancel_token.cancel();
                        break;
                    }
                }
            }
        })
        .await;
}

async fn handle_peer_channel(
    channel: (SendStream, RecvStream),
    peer_id: PeerId,
    state: SharedState,
) {
    let stream = io::join(channel.1, channel.0);
    let mut stream = LengthDelimitedCodec::builder()
        .length_field_type::<u16>()
        .new_framed(stream);

    let req_raw = match stream.next().await {
        Some(Ok(val)) => val,
        Some(Err(err)) => {
            error!(%peer_id, error = %err, "Failed to receive a request from peer");
            return;
        }
        None => {
            info!(%peer_id, "Opened a new stream and instantly closed it");
            return;
        }
    };

    let Ok(req) = decode::<PeerChannelReq>(&req_raw) else {
        error!(%peer_id, "Peer sent an invalid request");
        return;
    };

    match req {
        PeerChannelReq::ListShares => {
            let lock = state.read().await;
            let names = lock.get_share_names();
            let bytes = encode(&names);
            let result = stream.send(bytes.as_slice()).await;
            if let Err(err) = result {
                error!(%peer_id, error = %err, "Failed to send an init response");
            }
        }
    }
}

#[derive(Encode, Decode, Clone, Debug)]
enum PeerChannelReq {
    ListShares,
}

pub trait PeerReq {
    type Resp;

    async fn send(self, channel: (SendStream, RecvStream)) -> io::Result<Self::Resp>;
}

pub struct ListShares;

impl PeerReq for ListShares {
    type Resp = Vec<ShareName>;

    async fn send(self, channel: (SendStream, RecvStream)) -> io::Result<Self::Resp> {
        let stream = io::join(channel.1, channel.0);
        let mut stream = LengthDelimitedCodec::builder()
            .length_field_type::<u16>()
            .new_framed(stream);

        stream
            .send(encode(&PeerChannelReq::ListShares).as_slice())
            .await?;
        let resp_bytes = stream.next().await.ok_or(io::ErrorKind::UnexpectedEof)??;

        decode::<Self::Resp>(&resp_bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}
