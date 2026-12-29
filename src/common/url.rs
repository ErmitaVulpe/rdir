use std::{marker::PhantomData, net::SocketAddr, str::FromStr};

use bitcode::{Decode, Encode};
use derive_more::{Deref, Display, Error};
use tokio::{io, net::lookup_host};

use crate::server::NETWORK_PORT;

const SCHEME: &str = "rdir";

#[derive(Encode, Decode, Clone, Debug, Display, Deref)]
#[display("{_0}")]
pub struct UrlDto(String);

#[derive(Clone, Debug, Display)]
#[display("{url}")]
pub struct Url<T> {
    url: url::Url,
    _type: PhantomData<T>,
}

/// A URL marked with this points just to a server, like:
/// rdir://127.0.0.1
#[derive(Clone, Debug, Display)]
pub struct Server;
/// A URL marked with this points to a share on a server, like:
/// rdir://127.0.0.1/example
#[derive(Clone, Debug, Display)]
pub struct Share;

pub type ServerUrl = Url<Server>;
pub type ShareUrl = Url<Share>;

impl<T> Url<T> {
    fn base_parse(s: &str) -> Result<url::Url, UrlParseError> {
        let mut url = match url::Url::parse(s) {
            Ok(val) => val,
            Err(_) => {
                let with_scheme = format!("rdir://{s}");
                url::Url::parse(&with_scheme)?
            }
        };

        let scheme = url.scheme();
        if !scheme.is_empty() && scheme != SCHEME {
            return Err(UrlParseError::InvalidScheme);
        }
        if url.cannot_be_a_base() {
            return Err(UrlParseError::CannotBeABase);
        }
        if !url.has_host() {
            return Err(UrlParseError::NoHost);
        }

        if url.port() == Some(NETWORK_PORT) {
            url.set_port(None).unwrap();
        }

        url.set_scheme(SCHEME).unwrap();
        Ok(url)
    }

    pub fn dto(&self) -> UrlDto {
        UrlDto(self.to_string())
    }

    pub async fn socket_addrs(&self) -> io::Result<Vec<SocketAddr>> {
        let port = self.url.port().unwrap_or(NETWORK_PORT);

        match self.url.host().unwrap() {
            url::Host::Domain(domain) => lookup_host((domain, port))
                .await
                .map(|i| i.into_iter().collect()),
            url::Host::Ipv4(ipv4_addr) => lookup_host((ipv4_addr, port))
                .await
                .map(|i| i.into_iter().collect()),
            url::Host::Ipv6(ipv6_addr) => lookup_host((ipv6_addr, port))
                .await
                .map(|i| i.into_iter().collect()),
        }
    }
}

impl FromStr for Url<Server> {
    type Err = UrlParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let url = Self::base_parse(s)?;
        let path = url.path();
        if !path.is_empty() && path != "/" {
            return Err(UrlParseError::HasPath);
        }
        if url.fragment().is_some() {
            return Err(UrlParseError::HasFragment);
        }

        Ok(Self {
            url,
            _type: PhantomData,
        })
    }
}

impl FromStr for Url<Share> {
    type Err = UrlParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let url = Self::base_parse(s)?;
        let mut segments = url.path_segments().unwrap();
        if segments.next().is_none() {
            return Err(UrlParseError::HasNoPath);
        }
        if segments.next().is_some() {
            return Err(UrlParseError::HasFilePath);
        }
        if url.fragment().is_some() {
            return Err(UrlParseError::HasFragment);
        }

        Ok(Self {
            url,
            _type: PhantomData,
        })
    }
}

#[derive(Encode, Decode, Clone, Debug, Display, Error)]
pub enum UrlParseError {
    #[display("Failed to parse the URL: {_0}")]
    Url(#[error(ignore)] String),
    #[display("Invalid URL scheme, must be \"rdir\" or empty")]
    InvalidScheme,
    #[display("This is a cannot-be-a-base URL")]
    CannotBeABase,
    #[display("URL has no host")]
    NoHost,
    #[display("URL has a fragment")]
    HasFragment,
    #[display("URL has path")]
    HasPath,
    #[display("URL has no path")]
    HasNoPath,
    #[display("URL contains file path")]
    HasFilePath,
}

impl From<url::ParseError> for UrlParseError {
    fn from(value: url::ParseError) -> Self {
        Self::Url(value.to_string())
    }
}
