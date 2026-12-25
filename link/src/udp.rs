//! UDP sockets that keep receiving, whatever happened to the packets they sent.
use std::net::SocketAddr;
use tokio::net::UdpSocket;

/// Windows reports a packet that found nobody ("port unreachable") as an error of the socket that sent it, and tokio
/// then never hears of the packets that come after it. ICE sends to addresses that may not exist, so it has to be off.
pub async fn bind(address: SocketAddr) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind(address).await?;
    #[cfg(windows)]
    ignore_lost_packets(&socket)?;
    Ok(socket)
}

#[cfg(windows)]
fn ignore_lost_packets(socket: &UdpSocket) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{WSAIoctl, SIO_UDP_CONNRESET, SIO_UDP_NETRESET, SOCKET};
    for report in [SIO_UDP_CONNRESET, SIO_UDP_NETRESET] {
        let (off, mut written) = (0u32, 0u32);
        // SAFETY: the socket is open, and Windows only reads the four bytes of `off`, before it returns.
        let result = unsafe {
            WSAIoctl(
                socket.as_raw_socket() as SOCKET,
                report,
                (&raw const off).cast(),
                size_of_val(&off) as u32,
                std::ptr::null_mut(),
                0,
                &mut written,
                std::ptr::null_mut(),
                None,
            )
        };
        if result != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn receives_after_a_packet_found_nobody() {
        let local: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let (socket, friend) = (bind(local).await.unwrap(), bind(local).await.unwrap());
        // A port that was free a moment ago, and is again.
        let nobody = bind(local).await.unwrap().local_addr().unwrap();
        let mut buffer = [0; 8];
        for _ in 0..3 {
            socket.send_to(b"anyone?", nobody).await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
            friend.send_to(b"yes", socket.local_addr().unwrap()).await.unwrap();
            let got = tokio::time::timeout(Duration::from_secs(2), socket.recv_from(&mut buffer)).await;
            assert_eq!(got.expect("nothing arrived").unwrap().0, 3);
        }
    }
}
