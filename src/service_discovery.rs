use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use plaza_foundation::core::{PlazaResult, PlazaError};

/// Describes a service endpoint exposed by a PlazaVM instance.
#[derive(Debug, Clone)]
pub struct ServiceEndpoint {
    pub instance_id: String,
    pub service_name: String,
    pub ip: Ipv4Addr,
    pub port: u16,
    pub protocol: ServiceProtocol,
    pub metadata: HashMap<String, String>,
    pub registered_at: Instant,
    pub ttl: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceProtocol {
    Http,
    Grpc,
    Tcp,
    Udp,
}

/// Health status of a discovered service
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceHealth {
    Healthy,
    Degraded,
    Unhealthy,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct ServiceRecord {
    pub endpoint: ServiceEndpoint,
    pub health: ServiceHealth,
    pub last_heartbeat: Instant,
}

/// The ServiceDiscovery registry enables PlazaVM instances to announce services
/// and discover each other by name — a lightweight alternative to consul/etcd
/// scoped entirely within the PlazaVM virtual network.
pub struct ServiceDiscovery {
    /// service_name -> list of records providing that service
    registry: RwLock<HashMap<String, Vec<ServiceRecord>>>,
    heartbeat_timeout: Duration,
}

impl ServiceDiscovery {
    pub fn new() -> Self {
        Self {
            registry: RwLock::new(HashMap::new()),
            heartbeat_timeout: Duration::from_secs(30),
        }
    }

    pub fn with_heartbeat_timeout(mut self, timeout: Duration) -> Self {
        self.heartbeat_timeout = timeout;
        self
    }

    /// Register a service endpoint into the discovery registry.
    pub async fn register_service(&self, endpoint: ServiceEndpoint) -> PlazaResult<()> {
        let mut registry = self.registry.write().await;
        let records = registry.entry(endpoint.service_name.clone()).or_insert_with(Vec::new);

        // Prevent duplicate registrations from the same instance + port
        let already_exists = records.iter().any(|r| {
            r.endpoint.instance_id == endpoint.instance_id
                && r.endpoint.port == endpoint.port
        });

        if already_exists {
            return Err(PlazaError::Internal(format!(
                "Service {}:{} from instance {} already registered",
                endpoint.service_name, endpoint.port, endpoint.instance_id
            )));
        }

        records.push(ServiceRecord {
            endpoint,
            health: ServiceHealth::Healthy,
            last_heartbeat: Instant::now(),
        });

        Ok(())
    }

    /// Deregister all services for a given instance (e.g. on instance shutdown).
    pub async fn deregister_instance(&self, instance_id: &str) {
        let mut registry = self.registry.write().await;
        for records in registry.values_mut() {
            records.retain(|r| r.endpoint.instance_id != instance_id);
        }
    }

    /// Deregister a specific service by name and instance.
    pub async fn deregister_service(&self, service_name: &str, instance_id: &str) -> PlazaResult<()> {
        let mut registry = self.registry.write().await;
        if let Some(records) = registry.get_mut(service_name) {
            let original_len = records.len();
            records.retain(|r| r.endpoint.instance_id != instance_id);
            if records.len() == original_len {
                return Err(PlazaError::NotFound(format!(
                    "No service '{}' from instance '{}'", service_name, instance_id
                )));
            }
            Ok(())
        } else {
            Err(PlazaError::NotFound(format!("Service '{}' not found", service_name)))
        }
    }

    /// Discover all healthy endpoints for a given service name.
    pub async fn discover(&self, service_name: &str) -> Vec<ServiceEndpoint> {
        let registry = self.registry.read().await;
        let now = Instant::now();

        registry
            .get(service_name)
            .map(|records| {
                records
                    .iter()
                    .filter(|r| {
                        r.health == ServiceHealth::Healthy
                            && now.duration_since(r.last_heartbeat) < self.heartbeat_timeout
                    })
                    .map(|r| r.endpoint.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Discover a single healthy endpoint (simple round-robin by returning the first).
    pub async fn discover_one(&self, service_name: &str) -> Option<ServiceEndpoint> {
        self.discover(service_name).await.into_iter().next()
    }

    /// Receive a heartbeat from an instance for a specific service.
    pub async fn heartbeat(&self, service_name: &str, instance_id: &str) -> PlazaResult<()> {
        let mut registry = self.registry.write().await;
        if let Some(records) = registry.get_mut(service_name) {
            for record in records.iter_mut() {
                if record.endpoint.instance_id == instance_id {
                    record.last_heartbeat = Instant::now();
                    record.health = ServiceHealth::Healthy;
                    return Ok(());
                }
            }
        }
        Err(PlazaError::NotFound(format!(
            "No service '{}' from instance '{}'", service_name, instance_id
        )))
    }

    /// Mark a service as unhealthy (e.g. after failed health checks).
    pub async fn mark_unhealthy(&self, service_name: &str, instance_id: &str) -> PlazaResult<()> {
        let mut registry = self.registry.write().await;
        if let Some(records) = registry.get_mut(service_name) {
            for record in records.iter_mut() {
                if record.endpoint.instance_id == instance_id {
                    record.health = ServiceHealth::Unhealthy;
                    return Ok(());
                }
            }
        }
        Err(PlazaError::NotFound(format!(
            "No service '{}' from instance '{}'", service_name, instance_id
        )))
    }

    /// Prune all stale service records that have exceeded the heartbeat timeout.
    pub async fn prune_stale(&self) -> usize {
        let mut registry = self.registry.write().await;
        let now = Instant::now();
        let mut removed = 0;

        for records in registry.values_mut() {
            let before = records.len();
            records.retain(|r| now.duration_since(r.last_heartbeat) < self.heartbeat_timeout);
            removed += before - records.len();
        }

        removed
    }

    /// List all known services (including unhealthy ones).
    pub async fn list_all_services(&self) -> HashMap<String, Vec<ServiceRecord>> {
        let registry = self.registry.read().await;
        registry.clone()
    }
}
