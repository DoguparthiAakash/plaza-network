//! # plaza-network
//!
//! Comprehensive virtual networking stack for PlazaVM.
//!
//! Provides:
//! - **Virtual Networks** with IPAM (IP Address Management) and subnet isolation
//! - **Firewall & Isolation** via a default-deny capability-based policy engine
//! - **Port Forwarding** for mapping host TCP ports to guest IPs
//! - **DNS Resolution** for local `.plaza.local` hostname lookups
//! - **Service Discovery** for inter-instance service registration & discovery

pub mod dns;
pub mod isolation;
pub mod port_forward;
pub mod service_discovery;
pub mod virtual_net;

use std::net::Ipv4Addr;
use std::sync::Arc;
use plaza_foundation::core::{PlazaResult, PlazaError};

pub use dns::DnsResolver;
pub use isolation::{NetworkIsolation, FirewallRule, TrafficDirection, Protocol};
pub use port_forward::{PortForwarder, PortMapping};
pub use service_discovery::{ServiceDiscovery, ServiceEndpoint, ServiceProtocol};
pub use virtual_net::{VirtualNetwork, VirtualNetworkManager};

/// The top-level `NetworkService` composes all networking subsystems into
/// a single cohesive API for the PlazaVM runtime to consume.
pub struct NetworkService {
    pub networks: Arc<VirtualNetworkManager>,
    pub dns: Arc<DnsResolver>,
    pub firewall: Arc<NetworkIsolation>,
    pub port_forwarder: Arc<PortForwarder>,
    pub discovery: Arc<ServiceDiscovery>,
}

impl NetworkService {
    pub fn new() -> Self {
        Self {
            networks: Arc::new(VirtualNetworkManager::new()),
            dns: Arc::new(DnsResolver::default()),
            firewall: Arc::new(NetworkIsolation::new()),
            port_forwarder: Arc::new(PortForwarder::new()),
            discovery: Arc::new(ServiceDiscovery::new()),
        }
    }

    /// Provisions a full network stack for a new VM instance:
    /// 1. Creates or joins a virtual network
    /// 2. Allocates an IP via IPAM
    /// 3. Registers a DNS hostname
    /// 4. Applies default-deny firewall isolation
    pub async fn provision_instance(
        &self,
        instance_id: &str,
        network_name: &str,
        hostname: &str,
    ) -> PlazaResult<Ipv4Addr> {
        // 1. Get or create network
        let net = match self.networks.get_network(network_name).await {
            Some(n) => n,
            None => {
                // Auto-create a default network if it doesn't exist
                self.networks.create_network(
                    network_name,
                    Ipv4Addr::new(10, 42, 0, 0),
                    16,
                ).await?
            }
        };

        // 2. Attach instance (allocates IP from IPAM)
        let ip = net.attach_instance(instance_id).await?;

        // 3. Register DNS
        self.dns.register(hostname, ip).await?;

        // 4. Apply default-deny firewall
        self.firewall.isolate_instance(instance_id).await?;

        Ok(ip)
    }

    /// Tears down all network resources for a given instance.
    pub async fn deprovision_instance(
        &self,
        instance_id: &str,
        network_name: &str,
        hostname: &str,
    ) -> PlazaResult<()> {
        // Remove DNS
        let _ = self.dns.unregister(hostname).await;

        // Remove port forwarding
        self.port_forwarder.stop_instance_forwarding(instance_id).await?;

        // Remove firewall rules
        self.firewall.revoke_all(instance_id).await?;

        // Deregister from service discovery
        self.discovery.deregister_instance(instance_id).await;

        // Detach from network (reclaim IP)
        if let Some(net) = self.networks.get_network(network_name).await {
            net.detach_instance(instance_id).await;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_full_network_lifecycle() {
        let svc = NetworkService::new();

        // Provision an instance
        let ip = svc.provision_instance("vm-1", "default", "webserver").await.unwrap();
        assert!(ip.octets()[0] == 10);
        assert!(ip.octets()[1] == 42);

        // DNS should resolve
        let resolved = svc.dns.resolve_short("webserver").await;
        assert_eq!(resolved, Some(ip));

        // Firewall should default-deny
        let allowed = svc.firewall.is_allowed(
            "vm-1",
            TrafficDirection::Ingress,
            Protocol::Tcp,
            80,
            Ipv4Addr::new(192, 168, 1, 1),
        ).await;
        assert!(!allowed, "Default-deny should block");

        // Explicitly allow HTTP ingress
        svc.firewall.add_rule("vm-1", FirewallRule {
            direction: TrafficDirection::Ingress,
            protocol: Protocol::Tcp,
            port: Some(80),
            remote_ip: None,
        }).await.unwrap();

        let allowed = svc.firewall.is_allowed(
            "vm-1",
            TrafficDirection::Ingress,
            Protocol::Tcp,
            80,
            Ipv4Addr::new(192, 168, 1, 1),
        ).await;
        assert!(allowed, "Explicit rule should allow");

        // Deprovision
        svc.deprovision_instance("vm-1", "default", "webserver").await.unwrap();

        // DNS should no longer resolve
        let resolved = svc.dns.resolve_short("webserver").await;
        assert_eq!(resolved, None);
    }

    #[tokio::test]
    async fn test_ipam_allocation() {
        let svc = NetworkService::new();
        let ip1 = svc.provision_instance("vm-a", "testnet", "alpha").await.unwrap();
        let ip2 = svc.provision_instance("vm-b", "testnet", "beta").await.unwrap();
        assert_ne!(ip1, ip2, "Each instance must get a unique IP");
    }

    #[tokio::test]
    async fn test_service_discovery_lifecycle() {
        let svc = NetworkService::new();
        let ip = svc.provision_instance("vm-db", "svcnet", "postgres").await.unwrap();

        // Register a service
        svc.discovery.register_service(ServiceEndpoint {
            instance_id: "vm-db".into(),
            service_name: "postgres".into(),
            ip,
            port: 5432,
            protocol: ServiceProtocol::Tcp,
            metadata: Default::default(),
            registered_at: std::time::Instant::now(),
            ttl: std::time::Duration::from_secs(60),
        }).await.unwrap();

        // Discover it
        let endpoints = svc.discovery.discover("postgres").await;
        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints[0].port, 5432);

        // Deregister
        svc.discovery.deregister_instance("vm-db").await;
        let endpoints = svc.discovery.discover("postgres").await;
        assert!(endpoints.is_empty());
    }
}
