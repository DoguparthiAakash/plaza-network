use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{RwLock, watch};
use plaza_foundation::core::{PlazaResult, PlazaError};
use tracing::{info, error, warn};

#[derive(Debug, Clone)]
pub struct PortMapping {
    pub instance_id: String,
    pub host_port: u16,
    pub guest_ip: Ipv4Addr,
    pub guest_port: u16,
}

/// The PortForwarder maps host ports to guest IPs inside the virtual network.
pub struct PortForwarder {
    active_mappings: RwLock<HashMap<u16, (PortMapping, watch::Sender<bool>)>>,
}

impl PortForwarder {
    pub fn new() -> Self {
        Self {
            active_mappings: RwLock::new(HashMap::new()),
        }
    }

    /// Set up a port forwarding rule and spawn the async TCP forwarder task.
    pub async fn forward_tcp_port(&self, mapping: PortMapping) -> PlazaResult<()> {
        let mut active = self.active_mappings.write().await;
        
        if active.contains_key(&mapping.host_port) {
            return Err(PlazaError::Internal(format!("Host port {} is already in use", mapping.host_port)));
        }
        
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        active.insert(mapping.host_port, (mapping.clone(), shutdown_tx));
        
        let map_clone = mapping.clone();
        
        // Spawn the port forwarding listener task
        tokio::spawn(async move {
            let bind_addr = SocketAddr::from(([0, 0, 0, 0], map_clone.host_port));
            let listener = match TcpListener::bind(bind_addr).await {
                Ok(l) => l,
                Err(e) => {
                    error!("Failed to bind to host port {}: {}", map_clone.host_port, e);
                    return;
                }
            };
            
            info!("Port forwarding started: Host {} -> Guest {}:{}", map_clone.host_port, map_clone.guest_ip, map_clone.guest_port);
            
            loop {
                tokio::select! {
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((client_stream, addr)) => {
                                info!("Accepted connection from {} on port {}", addr, map_clone.host_port);
                                let m = map_clone.clone();
                                tokio::spawn(async move {
                                    if let Err(e) = Self::handle_tcp_connection(client_stream, m).await {
                                        warn!("Error in port forward connection: {}", e);
                                    }
                                });
                            }
                            Err(e) => {
                                error!("Failed to accept connection on port {}: {}", map_clone.host_port, e);
                            }
                        }
                    }
                    _ = shutdown_rx.clone().changed() => {
                        info!("Shutting down port forwarding on port {}", map_clone.host_port);
                        break;
                    }
                }
            }
        });

        Ok(())
    }

    /// Stops forwarding for a specific host port
    pub async fn stop_forwarding(&self, host_port: u16) -> PlazaResult<()> {
        let mut active = self.active_mappings.write().await;
        if let Some((_, shutdown_tx)) = active.remove(&host_port) {
            let _ = shutdown_tx.send(true);
            Ok(())
        } else {
            Err(PlazaError::NotFound(format!("Port mapping for host port {} not found", host_port)))
        }
    }
    
    /// Stops all forwarding for a specific instance
    pub async fn stop_instance_forwarding(&self, instance_id: &str) -> PlazaResult<()> {
        let mut active = self.active_mappings.write().await;
        let mut to_remove = Vec::new();
        
        for (port, (mapping, _)) in active.iter() {
            if mapping.instance_id == instance_id {
                to_remove.push(*port);
            }
        }
        
        for port in to_remove {
            if let Some((_, shutdown_tx)) = active.remove(&port) {
                let _ = shutdown_tx.send(true);
            }
        }
        
        Ok(())
    }

    async fn handle_tcp_connection(mut client_stream: TcpStream, mapping: PortMapping) -> PlazaResult<()> {
        let target_addr = SocketAddr::from((mapping.guest_ip, mapping.guest_port));
        let mut guest_stream = TcpStream::connect(target_addr).await.map_err(|e| {
            PlazaError::Network(format!("Failed to connect to guest IP {}: {}", target_addr, e))
        })?;
        
        let (mut client_read, mut client_write) = client_stream.split();
        let (mut guest_read, mut guest_write) = guest_stream.split();
        
        let client_to_guest = tokio::io::copy(&mut client_read, &mut guest_write);
        let guest_to_client = tokio::io::copy(&mut guest_read, &mut client_write);
        
        tokio::try_join!(client_to_guest, guest_to_client).map_err(|e| {
            PlazaError::Network(format!("I/O error during port forwarding: {}", e))
        })?;
        
        Ok(())
    }
}
