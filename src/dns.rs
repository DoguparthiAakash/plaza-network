use std::collections::HashMap;
use std::net::Ipv4Addr;
use tokio::sync::RwLock;
use plaza_foundation::core::{PlazaResult, PlazaError};

/// A local DNS resolver mapping hostnames to IPs inside the virtual network.
pub struct DnsResolver {
    records: RwLock<HashMap<String, Ipv4Addr>>,
    domain_suffix: String,
}

impl Default for DnsResolver {
    fn default() -> Self {
        Self::new("plaza.local")
    }
}

impl DnsResolver {
    pub fn new(domain_suffix: &str) -> Self {
        Self {
            records: RwLock::new(HashMap::new()),
            domain_suffix: domain_suffix.to_string(),
        }
    }

    /// Registers a hostname to an IP address. 
    /// e.g. register("db1", 10.42.0.5) -> "db1.plaza.local" resolves to 10.42.0.5
    pub async fn register(&self, hostname: &str, ip: Ipv4Addr) -> PlazaResult<()> {
        let fqdn = format!("{}.{}", hostname, self.domain_suffix);
        let mut records = self.records.write().await;
        
        if records.contains_key(&fqdn) {
            return Err(PlazaError::Internal(format!("Hostname {} is already registered", fqdn)));
        }
        
        records.insert(fqdn, ip);
        Ok(())
    }

    /// Unregisters a hostname
    pub async fn unregister(&self, hostname: &str) -> PlazaResult<()> {
        let fqdn = format!("{}.{}", hostname, self.domain_suffix);
        let mut records = self.records.write().await;
        
        if records.remove(&fqdn).is_none() {
            return Err(PlazaError::NotFound(format!("Hostname {} not found", fqdn)));
        }
        
        Ok(())
    }

    /// Resolves an FQDN to an IPv4 Address
    pub async fn resolve(&self, fqdn: &str) -> Option<Ipv4Addr> {
        let records = self.records.read().await;
        records.get(fqdn).cloned()
    }

    /// Resolves a short hostname, automatically appending the domain suffix
    pub async fn resolve_short(&self, hostname: &str) -> Option<Ipv4Addr> {
        let fqdn = format!("{}.{}", hostname, self.domain_suffix);
        self.resolve(&fqdn).await
    }
    
    /// Lists all registered records
    pub async fn list_records(&self) -> HashMap<String, Ipv4Addr> {
        let records = self.records.read().await;
        records.clone()
    }
}
