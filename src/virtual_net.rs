use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::Arc;
use tokio::sync::RwLock;
use plaza_foundation::core::{PlazaResult, PlazaError};

/// IP Address Management (IPAM) for a virtual network subnet.
#[derive(Debug, Clone)]
pub struct Ipam {
    network_address: u32, // Network address in host byte order
    prefix_len: u8,
    allocated: HashSet<u32>,
    next_ip: u32,
    total_ips: u32,
}

impl Ipam {
    pub fn new(cidr_base: Ipv4Addr, prefix_len: u8) -> PlazaResult<Self> {
        if prefix_len > 32 {
            return Err(PlazaError::Internal("Invalid prefix length".into()));
        }
        let base_u32 = u32::from(cidr_base);
        let mask = !((1 << (32 - prefix_len)) - 1);
        let network_address = base_u32 & mask;
        let total_ips = 1 << (32 - prefix_len);
        
        Ok(Self {
            network_address,
            prefix_len,
            allocated: HashSet::new(),
            next_ip: 2, // Skip .0 (network) and .1 (gateway)
            total_ips,
        })
    }

    pub fn allocate(&mut self) -> PlazaResult<Ipv4Addr> {
        if self.allocated.len() as u32 >= self.total_ips - 3 {
            return Err(PlazaError::Internal("IP Pool exhausted".into()));
        }

        // Simple linear search for next available IP
        let mut attempts = 0;
        loop {
            let candidate = self.network_address + self.next_ip;
            self.next_ip += 1;
            
            // Wrap around excluding broadcast and gateway
            if self.next_ip >= self.total_ips - 1 {
                self.next_ip = 2;
            }

            if !self.allocated.contains(&candidate) {
                self.allocated.insert(candidate);
                return Ok(Ipv4Addr::from(candidate));
            }
            
            attempts += 1;
            if attempts > self.total_ips {
                return Err(PlazaError::Internal("Failed to allocate IP".into()));
            }
        }
    }

    pub fn allocate_static(&mut self, ip: Ipv4Addr) -> PlazaResult<()> {
        let ip_u32 = u32::from(ip);
        let mask = !((1 << (32 - self.prefix_len)) - 1);
        
        if (ip_u32 & mask) != self.network_address {
            return Err(PlazaError::Internal("IP address outside subnet scope".into()));
        }
        
        if self.allocated.contains(&ip_u32) {
            return Err(PlazaError::Internal("IP address already allocated".into()));
        }
        
        self.allocated.insert(ip_u32);
        Ok(())
    }

    pub fn release(&mut self, ip: Ipv4Addr) {
        self.allocated.remove(&u32::from(ip));
    }
}

/// Represents a PlazaVM Virtual Bridge Network
#[derive(Debug, Clone)]
pub struct VirtualNetwork {
    pub id: String,
    pub name: String,
    pub gateway: Ipv4Addr,
    pub ipam: Arc<RwLock<Ipam>>,
    pub connected_interfaces: Arc<RwLock<HashMap<String, Ipv4Addr>>>, // VM ID -> Interface IP
}

impl VirtualNetwork {
    pub fn new(name: &str, cidr_base: Ipv4Addr, prefix: u8) -> PlazaResult<Self> {
        let mut ipam = Ipam::new(cidr_base, prefix)?;
        
        // Gateway is automatically .1 in this naive design
        let gw_u32 = u32::from(cidr_base) & !((1 << (32 - prefix)) - 1) | 1;
        let gateway = Ipv4Addr::from(gw_u32);
        
        ipam.allocated.insert(gw_u32);
        
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            gateway,
            ipam: Arc::new(RwLock::new(ipam)),
            connected_interfaces: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    /// Attaches an instance to the network and allocates an IP.
    pub async fn attach_instance(&self, instance_id: &str) -> PlazaResult<Ipv4Addr> {
        let mut ipam = self.ipam.write().await;
        let ip = ipam.allocate()?;
        
        let mut interfaces = self.connected_interfaces.write().await;
        interfaces.insert(instance_id.to_string(), ip);
        
        Ok(ip)
    }

    /// Attaches an instance to the network with a specific static IP.
    pub async fn attach_instance_static(&self, instance_id: &str, ip: Ipv4Addr) -> PlazaResult<()> {
        let mut ipam = self.ipam.write().await;
        ipam.allocate_static(ip)?;
        
        let mut interfaces = self.connected_interfaces.write().await;
        interfaces.insert(instance_id.to_string(), ip);
        
        Ok(())
    }

    /// Detaches an instance from the network and reclaims its IP.
    pub async fn detach_instance(&self, instance_id: &str) {
        let mut interfaces = self.connected_interfaces.write().await;
        if let Some(ip) = interfaces.remove(instance_id) {
            let mut ipam = self.ipam.write().await;
            ipam.release(ip);
        }
    }
}

/// The global registry for managing all virtual networks on the host.
pub struct VirtualNetworkManager {
    networks: RwLock<HashMap<String, VirtualNetwork>>,
}

impl VirtualNetworkManager {
    pub fn new() -> Self {
        Self {
            networks: RwLock::new(HashMap::new()),
        }
    }
    
    pub async fn create_network(&self, name: &str, base_ip: Ipv4Addr, prefix: u8) -> PlazaResult<VirtualNetwork> {
        let net = VirtualNetwork::new(name, base_ip, prefix)?;
        let mut lock = self.networks.write().await;
        lock.insert(net.name.clone(), net.clone());
        Ok(net)
    }
    
    pub async fn get_network(&self, name: &str) -> Option<VirtualNetwork> {
        let lock = self.networks.read().await;
        lock.get(name).cloned()
    }
    
    pub async fn remove_network(&self, name: &str) -> PlazaResult<()> {
        let mut lock = self.networks.write().await;
        lock.remove(name).ok_or_else(|| PlazaError::Internal("Network not found".into()))?;
        Ok(())
    }
}
