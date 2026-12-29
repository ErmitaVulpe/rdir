use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    net::SocketAddr,
    path::PathBuf,
    sync::Arc,
};

use bimap::BiBTreeMap;
use bitcode::{Decode, Encode};
use derive_more::{Deref, Display, Error};
use tokio::{io, sync::RwLock, task::JoinSet};
use tokio_util::sync::CancellationToken;

use crate::{
    common::{
        PeersDto, RemoteSharesDto,
        shares::ShareName,
        url::{ServerUrl, ShareUrl},
    },
    server::{
        SERVER_CANCEL,
        peer::{self, PeerId, PeerReq, call::CallPeerError},
    },
};

// pub type SharedState = Arc<RwLock<State>>;
#[derive(Clone, Deref)]
pub struct SharedState(Arc<RwLock<State>>);

impl SharedState {
    pub fn new(endpoint: quinn::Endpoint) -> Self {
        Self(Arc::new(RwLock::new(State::new(endpoint))))
    }

    pub async fn call_peer(&self, server_url: ServerUrl) -> Result<PeerId, CallPeerError> {
        let sockets = server_url.socket_addrs().await?;
        let read_lock = self.read().await;

        // Check if a peer connected by this socket currently exists
        for sock in &sockets {
            if let Some(peer_id) = read_lock.peer_sockets.get_by_right(sock) {
                // TODO this should prolong the timout timer
                return Ok(peer_id.to_owned());
            }
        }

        // If not connection to this authority exists, try each IP
        let mut set: JoinSet<_> = sockets
            .into_iter()
            .map(|s| {
                let endpoint = read_lock.endpoint.clone();
                async move {
                    let conn = endpoint.connect(s, "localhost")?.await?;
                    anyhow::Ok(conn)
                }
            })
            .collect();
        drop(read_lock);

        while let Some(conn) = set.join_next().await {
            if let Ok(Ok(conn)) = conn {
                set.abort_all();
                let peer_id = PeerId::try_from(&conn).unwrap();
                let mut lock = self.write().await;

                lock.peer_sockets
                    .insert(peer_id.clone(), conn.remote_address());
                let peer = Peer::new(conn, peer_id.clone());
                lock.peers.insert(peer_id.clone(), peer);
                return Ok(peer_id);
            }
        }

        Err(CallPeerError::NoPeerReached)
    }
}

pub struct State {
    peers: BTreeMap<PeerId, Peer>,
    peer_sockets: BiBTreeMap<PeerId, SocketAddr>,
    remote_shares: BTreeMap<ShareUrl, RemoteShare>,
    local_shares: BTreeMap<ShareName, Share>,

    endpoint: quinn::Endpoint,
}

impl State {
    pub fn new(endpoint: quinn::Endpoint) -> Self {
        Self {
            peers: Default::default(),
            peer_sockets: Default::default(),
            remote_shares: Default::default(),
            local_shares: Default::default(),
            endpoint,
        }
    }

    pub fn get_endpoint(&self) -> &quinn::Endpoint {
        &self.endpoint
    }

    pub fn get_share_names(&self) -> Vec<ShareName> {
        self.local_shares.keys().cloned().collect()
    }

    pub fn peers_dto(&self) -> PeersDto {
        todo!()
        // let mut data = BTreeMap::new();
        // for (peer_id, peer) in &self.peers {
        //     data.insert(peer_id.clone(), peer.address);
        // }
        //
        // PeersDto(data)
    }

    pub fn get_peer(&self, peer_id: &PeerId) -> Option<&Peer> {
        self.peers.get(peer_id)
    }

    pub fn remote_shares_dto(&self) -> RemoteSharesDto {
        todo!()
        // let mut data = BTreeMap::new();
        // for (remote_share_name, remote_share) in &self.remote_shares {
        //     let entry = data.entry(remote_share_name.addr.clone());
        //     match entry {
        //         Entry::Vacant(entry) => {
        //             entry.insert(vec![RemoteShareDto::from(remote_share)]);
        //         }
        //         Entry::Occupied(mut entry) => {
        //             entry.get_mut().push(RemoteShareDto::from(remote_share));
        //         }
        //     }
        // }
        //
        // RemoteSharesDto(data)
    }

    pub fn shares(&self) -> &BTreeMap<ShareName, Share> {
        &self.local_shares
    }

    pub fn new_peer_connection(&mut self, mut peer_data: Peer) -> Result<(), StateError> {
        match self.peers.entry(peer_data.peer_id) {
            Entry::Vacant(entry) => {
                peer_data.peer_id = entry.key().to_owned();
                entry.insert(peer_data);
                Ok(())
            }
            Entry::Occupied(_) => Err(StateError::PeerAlreadyConnected),
        }
    }

    pub fn create_share(&mut self, mut share: Share) -> Result<(), StateError> {
        let share_name = share.name;
        let entry = self.local_shares.entry(share_name);
        match entry {
            Entry::Vacant(entry) => {
                share.name = entry.key().clone();
                entry.insert(share);
                Ok(())
            }
            Entry::Occupied(_) => Err(StateError::RepeatedShare),
        }
    }

    pub fn remove_share(&mut self, name: &ShareName) -> Result<(), StateError> {
        todo!()
    }

    pub fn exit_remote_share(&mut self, remote_share_name: ShareName) -> Result<(), StateError> {
        todo!()
        // let (remote_share_name, remote_share) = match remote_share_name {
        //     ShareName::Common(common_share_name) => {
        //         // lookup is O(n), could search by just a range since this is BTree
        //         let mut iter = self
        //             .remote_shares
        //             .iter()
        //             .filter(|(k, _)| k.name == common_share_name);
        //         let peer_entry = iter.next().ok_or(NoSuchRemoteShareError)?;
        //         if iter.next().is_some() {
        //             return Err(RemoteShareNameAmbiguousError.into());
        //         }
        //         self.remote_shares
        //             .remove_entry(&peer_entry.0.clone())
        //             .unwrap()
        //     }
        //     ShareName::Full(full_share_name) => self
        //         .remote_shares
        //         .remove_entry(&full_share_name)
        //         .ok_or(NoSuchRemoteShareError)?,
        // };
        //
        // let peer_id = remote_share.owner;
        // let peer = self.peers.get_mut(&peer_id).unwrap();
        // let res = peer.used_remote_shares.remove(&remote_share_name.name);
        // debug_assert!(res);
        // self.try_drop_peer(peer_id);
        // self.try_close_server();
        // Ok(())
    }

    /// Sends a global shutdown signal if server has no peers and no shares
    pub fn try_close_server(&self) {
        if self.peers.is_empty() && self.local_shares.is_empty() {
            SERVER_CANCEL.cancel();
        }
    }
}

#[derive(Encode, Decode, Clone, Debug, Display, Error)]
pub enum StateError {
    #[display("Established a second connection to a peer")]
    PeerAlreadyConnected,
    #[display("Share with this name already exists")]
    RepeatedShare,
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub peer_id: PeerId,
    conn: quinn::Connection,
    pub cancel_token: CancellationToken,
    /// Shares of the peer that we are using
    used_remote_shares: BTreeSet<ShareName>,
    /// Our shares that the peer is using
    used_shares: BTreeSet<ShareName>,
}

impl Peer {
    pub fn new(conn: quinn::Connection, peer_id: PeerId) -> Self {
        Self {
            peer_id,
            conn,
            cancel_token: SERVER_CANCEL.child_token(),
            used_remote_shares: Default::default(),
            used_shares: Default::default(),
        }
    }

    pub fn peer_conn(&self) -> PeerConn {
        PeerConn {
            inner: self.conn.clone(),
        }
    }
}

pub struct PeerConn {
    inner: quinn::Connection,
}

impl PeerConn {
    pub async fn list_shares(&self) -> io::Result<Vec<ShareName>> {
        let channel = self.inner.open_bi().await?;
        peer::ListShares.send(channel).await
    }
}

#[derive(Encode, Decode, Clone, Debug)]
pub struct Share {
    pub name: ShareName,
    pub path: String,
    pub participants: BTreeSet<PeerId>,
}

impl Share {
    pub fn new(name: ShareName, path: String) -> Self {
        Self {
            name,
            path,
            participants: Default::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct RemoteShare {
    owner: PeerId,
    pub name: ShareName,
    pub mount_path: PathBuf,
}
