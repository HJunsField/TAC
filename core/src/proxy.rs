use crate::session::{Endpoint, Failure};
use std::net::{IpAddr, SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    HttpConnect,
    Socks5,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyConfig {
    pub kind: ProxyKind,
    pub proxy: SocketAddr,
}

impl ProxyConfig {
    /// This checkpoint permits only explicitly selected literal loopback endpoints.
    pub fn target(&self, endpoint: &Endpoint) -> Result<SocketAddr, Failure> {
        let ip: IpAddr = endpoint
            .host()
            .parse()
            .map_err(|_| Failure::InvalidConfig)?;
        let target = SocketAddr::new(ip, endpoint.port());
        if !self.proxy.ip().is_loopback()
            || self.proxy.port() == 0
            || !ip.is_loopback()
            || target == self.proxy
        {
            return Err(Failure::InvalidConfig);
        }
        Ok(target)
    }
    pub(crate) async fn connect(&self, endpoint: &Endpoint) -> Result<TcpStream, Failure> {
        let target = self.target(endpoint)?;
        let mut stream = TcpStream::connect(self.proxy)
            .await
            .map_err(|_| Failure::Proxy)?;
        match self.kind {
            ProxyKind::HttpConnect => http_connect(&mut stream, target).await?,
            ProxyKind::Socks5 => socks5(&mut stream, target).await?,
        }
        Ok(stream)
    }
}
async fn http_connect(io: &mut TcpStream, target: SocketAddr) -> Result<(), Failure> {
    let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
    io.write_all(request.as_bytes())
        .await
        .map_err(|_| Failure::Proxy)?;
    // Preserve any SSH bytes after header terminator; never read ahead.
    let mut header = Vec::with_capacity(256);
    loop {
        if header.len() >= 8192 {
            return Err(Failure::Proxy);
        }
        header.push(io.read_u8().await.map_err(|_| Failure::Proxy)?);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let text = std::str::from_utf8(&header).map_err(|_| Failure::Proxy)?;
    let status = text.split("\r\n").next().ok_or(Failure::Proxy)?;
    let mut fields = status.splitn(3, ' ');
    let version = fields.next().ok_or(Failure::Proxy)?;
    let code = fields.next().ok_or(Failure::Proxy)?;
    if !matches!(version, "HTTP/1.0" | "HTTP/1.1")
        || code.len() != 3
        || !code.bytes().all(|b| b.is_ascii_digit())
        || !code.starts_with('2')
    {
        return Err(Failure::Proxy);
    }
    Ok(())
}
async fn socks5(io: &mut TcpStream, target: SocketAddr) -> Result<(), Failure> {
    // Explicit unauthenticated method only. Never supply SSH credentials to proxy.
    io.write_all(&[5, 1, 0]).await.map_err(|_| Failure::Proxy)?;
    let mut method = [0u8; 2];
    io.read_exact(&mut method)
        .await
        .map_err(|_| Failure::Proxy)?;
    if method != [5, 0] {
        return Err(Failure::Proxy);
    }
    let mut request = vec![5, 1, 0];
    match target.ip() {
        IpAddr::V4(ip) => {
            request.push(1);
            request.extend(ip.octets())
        }
        IpAddr::V6(ip) => {
            request.push(4);
            request.extend(ip.octets())
        }
    }
    request.extend(target.port().to_be_bytes());
    io.write_all(&request).await.map_err(|_| Failure::Proxy)?;
    let mut reply = [0u8; 4];
    io.read_exact(&mut reply)
        .await
        .map_err(|_| Failure::Proxy)?;
    if reply[..3] != [5, 0, 0] {
        return Err(Failure::Proxy);
    }
    let size = match reply[3] {
        1 => 4,
        4 => 16,
        3 => {
            let n = io.read_u8().await.map_err(|_| Failure::Proxy)?;
            if n == 0 {
                return Err(Failure::Proxy);
            }
            usize::from(n)
        }
        _ => return Err(Failure::Proxy),
    };
    let mut buffer = [0u8; 257];
    io.read_exact(&mut buffer[..size + 2])
        .await
        .map_err(|_| Failure::Proxy)?;
    Ok(())
}
