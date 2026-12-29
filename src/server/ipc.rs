use std::{path::Path, time::Duration};

use tokio::{
    net::{UnixListener, UnixStream},
    spawn,
};
use tokio_util::time::FutureExt;
use tracing::{debug, error, info};

use crate::{
    common::{
        ClientMessage, ConnectMessage, ServerResponse, ShareMessage, ipc::IpcStream,
        shares::ShareLocator,
    },
    server::{
        SERVER_CANCEL, ServerError,
        state::{Share, SharedState},
    },
};

pub const IPC_TIMEOUT: Duration = Duration::from_secs(2);

pub async fn accpet_client(listener: UnixListener, state: SharedState) {
    // client_id is only for more readable logs
    let mut client_id = 0;

    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                let state_clone = state.clone();
                spawn(async move {
                    handle_client(stream, &state_clone, client_id).await;
                    state_clone.read().await.try_close_server();
                });
                client_id += 1;
            }
            Err(e) => error!("Error while accepting a local client: {e}"),
        }
    }
}

#[tracing::instrument(skip(stream, state))]
async fn handle_client(stream: UnixStream, state: &SharedState, client_id: u64) {
    let mut stream = IpcStream::new_server(stream);
    let message = match stream.read_command().timeout(IPC_TIMEOUT).await {
        Ok(Ok(val)) => val,
        Ok(Err(_)) => {
            error!("Local client connection timed out");
            return;
        }
        Err(err) => {
            error!("Failed to receive a command from local client {err}");
            return;
        }
    };
    debug!("Client sent: {message:?}");

    let command_handling = async {
        match message {
            ClientMessage::Connect(message) => match message {
                ConnectMessage::Ls { authority } => {
                    let peer_id = state.call_peer(authority).await?;
                    let peer_conn = state.read().await.get_peer(&peer_id).unwrap().peer_conn();
                    let remote_shares = peer_conn
                        .list_shares()
                        .await
                        .map_err(|e| ServerError::PeerIo(e.to_string()))?;
                    Ok(ServerResponse::LsPeerShares(remote_shares))
                }
                ConnectMessage::Mount { path, name } => {
                    validate_path(&path)?;
                    mount_share(path, name, state.clone()).await
                }
                ConnectMessage::Unmount { name } => {
                    Ok(state.write().await.exit_remote_share(name).into())
                }
            },
            ClientMessage::Discover => todo!(),
            ClientMessage::Kill => {
                SERVER_CANCEL.cancel();
                Ok(ServerResponse::Ok)
            }
            ClientMessage::Ls => {
                let lock = state.read().await;
                Ok(ServerResponse::Status {
                    peers: lock.peers_dto(),
                    remote_shares: lock.remote_shares_dto(),
                    shares: lock.shares().to_owned(),
                })
            }
            ClientMessage::Ping => Ok(ServerResponse::Ok),
            ClientMessage::Share(message) => match message {
                ShareMessage::Ls => {
                    let shares = state.read().await.shares().to_owned();
                    Ok(ServerResponse::LsShares(shares))
                }
                ShareMessage::Remove { name } => Ok(state.write().await.remove_share(&name).into()),
                ShareMessage::Share { path, name } => {
                    validate_path(&path)?;
                    let name = if let Some(name) = name {
                        name
                    } else {
                        let path: &Path = path.as_ref();
                        path.file_name()
                            .ok_or(ServerError::PathNotDir)?
                            .to_string_lossy()
                            .to_string()
                            .parse()?
                    };
                    let share = Share::new(name, path);
                    let mut lock = state.write().await;
                    lock.create_share(share)?;
                    Ok(ServerResponse::Ok)
                }
            },
        }
    };

    tokio::select! {
        _ = stream.await_close() => {
            info!("Client cancelled the request");
        }

        resp = command_handling => {
            let resp = resp.unwrap_or_else(ServerResponse::from);
            if let ServerResponse::Err(e) = &resp {
                error!("Error while handling local client request: {e}");
            }
            let _ = stream.write_respone(&resp).await;
        }
    }
}

async fn mount_share(
    path: String,
    locator: ShareLocator,
    state: SharedState,
) -> Result<ServerResponse, ServerError> {
    todo!()
    // let authority = locator.authority;
    // let lock = state.read().await;
    // match lock.get_peers_by_socket().get_by_right(&authority) {
    //     Some(peer_id) => {
    //         drop(lock);
    //         todo!()
    //     }
    //     None => {
    //         let intent = PeerInitReq::JoinShare {
    //             name: locator.share_name,
    //             path,
    //         };
    //         drop(lock); // Needed to not clone state
    //         let resp = super::peer::call::call_peer(authority, intent, state).await?;
    //     }
    // };
    //
    // Ok(ServerResponse::Ok)
}

fn validate_path(path: impl AsRef<Path>) -> Result<(), ServerError> {
    let path_ref = path.as_ref();
    if path_ref.is_relative() {
        return Err(ServerError::RelativePath);
    }
    if !path_ref.is_dir() {
        return Err(ServerError::PathNotDir);
    }
    Ok(())
}
