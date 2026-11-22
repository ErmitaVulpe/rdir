use std::{
    fmt,
    net::{IpAddr, SocketAddr},
    str::FromStr,
};

use bitcode::{Decode, Encode};
use derive_more::{AsRef, Constructor, Display, Error, From, IsVariant};
use tokio::{io, net::lookup_host};

use crate::server::NETWORK_PORT;

pub const MAX_SHARE_NAME_LENGTH: usize = 256;

#[derive(Encode, Decode, Constructor, Clone, Debug)]
pub struct ShareLocator {
    pub authority: Authority,
    pub share_name: ShareName,
    pub fragment: Option<String>,
}

impl fmt::Display for ShareLocator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "rdir://{}/{}", self.authority, self.share_name)?;

        if let Some(fragment) = &self.fragment
            && !fragment.is_empty()
        {
            write!(f, "#{fragment}")?;
        }

        Ok(())
    }
}

impl FromStr for ShareLocator {
    type Err = ShareLocatorParseError;

    fn from_str(mut s: &str) -> Result<Self, Self::Err> {
        if let Some((schema, rest)) = s.split_once("://") {
            if schema != "rdir" {
                return Err(ShareLocatorParseError::InvalidSchema);
            }
            s = rest;
        }

        let (raw_authority, s) = s
            .split_once('/')
            .ok_or(ShareLocatorParseError::NoShareName)?;
        let authority = Authority::from_str(raw_authority)?;

        let (share_name, fragment) = match s.split_once('#') {
            Some((share_name, fragment)) => (share_name, Some(fragment.to_string())),
            None => (s, None),
        };

        if share_name.is_empty() {
            return Err(ShareLocatorParseError::NoShareName);
        }

        Ok(Self {
            authority,
            share_name: share_name.parse()?,
            fragment,
        })
    }
}

#[derive(Encode, Decode, Clone, Debug, Display, Error, From, PartialEq, Eq, IsVariant)]
pub enum ShareLocatorParseError {
    #[display("URL schema is not \"rdir\"")]
    InvalidSchema,
    AuthorityParse(AuthorityParseError),
    #[display("No share name given in URL path")]
    NoShareName,
    #[display("Share name is too long")]
    ShareNameTooLong(ValueTooLong),
}

impl From<(SocketAddr, ShareName)> for ShareLocator {
    fn from(value: (SocketAddr, ShareName)) -> Self {
        let (addr, name) = value;
        Self::new(addr.into(), name, None)
    }
}

#[derive(Encode, Decode, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Authority {
    pub domain: Domain,
    pub port: Option<u16>,
}

impl Authority {
    pub async fn to_socket_addrs(&self) -> io::Result<Vec<SocketAddr>> {
        let port = self.port.unwrap_or(NETWORK_PORT);

        match &self.domain {
            Domain::DnsName(dns_name) => lookup_host((dns_name.0.to_string(), port))
                .await
                .map(|i| i.into_iter().collect()),
            Domain::Ip(ip_addr) => lookup_host((*ip_addr, port))
                .await
                .map(|i| i.into_iter().collect()),
        }
    }
}

impl fmt::Display for Authority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.domain)?;

        if let Some(port) = &self.port {
            write!(f, ":{port}")?;
        }

        Ok(())
    }
}

impl FromStr for Authority {
    type Err = AuthorityParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (domain, port) = match s.split_once(':') {
            Some((domain, port)) => {
                let port = port
                    .parse::<u16>()
                    .map_err(|_| AuthorityParseError::InvalidPort)?;
                (domain, (port != NETWORK_PORT).then_some(port))
            }
            None => (s, None),
        };
        Ok(Self {
            domain: domain.parse()?,
            port,
        })
    }
}

#[derive(Encode, Decode, Clone, Debug, Display, Error, From, PartialEq, Eq, IsVariant)]
pub enum AuthorityParseError {
    #[display("Failed to parse the port number")]
    InvalidPort,
    DomainParse(InvalidDnsNameError),
}

impl From<SocketAddr> for Authority {
    fn from(value: SocketAddr) -> Self {
        Self {
            domain: value.ip().into(),
            port: Some(value.port()),
        }
    }
}

#[derive(Encode, Decode, Clone, Debug, Display, IsVariant, PartialEq, Eq, PartialOrd, Ord)]
pub enum Domain {
    #[display("{_0}")]
    DnsName(DnsName),
    #[display("{_0}")]
    Ip(IpAddr),
}

impl FromStr for Domain {
    type Err = InvalidDnsNameError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if let Ok(ip_addr) = IpAddr::from_str(s) {
            return Ok(ip_addr.into());
        }

        DnsName::from_str(s).map(Self::DnsName)
    }
}

#[derive(Encode, Decode, Clone, Debug, Display, Error, PartialEq, Eq)]
#[display("DNS name is invalid")]
pub struct InvalidDnsNameError;

impl From<IpAddr> for Domain {
    fn from(value: IpAddr) -> Self {
        Self::Ip(value)
    }
}

#[derive(Encode, Decode, Clone, Debug, Display, PartialEq, Eq, PartialOrd, Ord)]
pub struct DnsName(String);

impl FromStr for DnsName {
    type Err = InvalidDnsNameError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        validate_dns_name(s.as_bytes()).map(|_| Self(s.to_string()))
    }
}

const fn validate_dns_name(input: &[u8]) -> Result<(), InvalidDnsNameError> {
    enum State {
        Start,
        Next,
        NumericOnly { len: usize },
        NextAfterNumericOnly,
        Subsequent { len: usize },
        Hyphen { len: usize },
    }

    use State::*;
    let mut state = Start;

    /// "Labels must be 63 characters or less."
    const MAX_LABEL_LENGTH: usize = 63;

    /// https://devblogs.microsoft.com/oldnewthing/20120412-00/?p=7873
    const MAX_NAME_LENGTH: usize = 253;

    if input.len() > MAX_NAME_LENGTH {
        return Err(InvalidDnsNameError);
    }

    let mut idx = 0;
    while idx < input.len() {
        let ch = input[idx];
        state = match (state, ch) {
            (Start | Next | NextAfterNumericOnly | Hyphen { .. }, b'.') => {
                return Err(InvalidDnsNameError);
            }
            (Subsequent { .. }, b'.') => Next,
            (NumericOnly { .. }, b'.') => NextAfterNumericOnly,
            (Subsequent { len } | NumericOnly { len } | Hyphen { len }, _)
                if len >= MAX_LABEL_LENGTH =>
            {
                return Err(InvalidDnsNameError);
            }
            (Start | Next | NextAfterNumericOnly, b'0'..=b'9') => NumericOnly { len: 1 },
            (NumericOnly { len }, b'0'..=b'9') => NumericOnly { len: len + 1 },
            (Start | Next | NextAfterNumericOnly, b'a'..=b'z' | b'A'..=b'Z' | b'_') => {
                Subsequent { len: 1 }
            }
            (Subsequent { len } | NumericOnly { len } | Hyphen { len }, b'-') => {
                Hyphen { len: len + 1 }
            }
            (
                Subsequent { len } | NumericOnly { len } | Hyphen { len },
                b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'0'..=b'9',
            ) => Subsequent { len: len + 1 },
            _ => return Err(InvalidDnsNameError),
        };
        idx += 1;
    }

    if matches!(
        state,
        Start | Hyphen { .. } | NumericOnly { .. } | NextAfterNumericOnly
    ) {
        return Err(InvalidDnsNameError);
    }

    Ok(())
}

#[derive(Encode, Decode, AsRef, Clone, Debug, Display, PartialEq, Eq, PartialOrd, Ord)]
pub struct ShareName(String);

impl FromStr for ShareName {
    type Err = ValueTooLong;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.len() > MAX_SHARE_NAME_LENGTH {
            return Err(ValueTooLong(MAX_SHARE_NAME_LENGTH));
        }

        Ok(Self(s.to_string()))
    }
}

#[derive(Encode, Decode, Clone, Debug, Display, Error, PartialEq, Eq)]
#[display("Name of a share cannot exceed {_0} characters")]
pub struct ValueTooLong(#[error(ignore)] usize);
