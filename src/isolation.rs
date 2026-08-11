use std::collections::HashMap;
use std::net::Ipv4Addr;
use plaza_foundation::core::{PlazaResult, PlazaError};
use tokio::sync::RwLock;

/// Represents a direction for network traffic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrafficDirection {
    Ingress,
    Egress,
}

/// Represents a Layer 4 protocol
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Protocol {
    Tcp,
    Udp,
    Icmp,
    All,
}

/// A specific firewall rule granting explicit capability
#[derive(Debug, Clone)]
pub struct FirewallRule {
    pub direction: TrafficDirection,
    pub protocol: Protocol,
    pub port: Option<u16>,
    pub remote_ip: Option<Ipv4Addr>,
}

/// Handles the default-deny and capability-based policy engine for an instance.
#[derive(Debug)]
pub struct NetworkIsolation {
    /// Mapping of Instance ID to its explicit firewall rules
    instance_rules: RwLock<HashMap<String, Vec<FirewallRule>>>,
}

impl NetworkIsolation {
    pub fn new() -> Self {
        Self {
            instance_rules: RwLock::new(HashMap::new()),
        }
    }
    
    /// Initializes an instance with a strict default-deny policy.
    pub async fn isolate_instance(&self, instance_id: &str) -> PlazaResult<()> {
        let mut rules = self.instance_rules.write().await;
        // The absence of any rules or explicitly empty list enforces default-deny.
        rules.insert(instance_id.to_string(), Vec::new());
        Ok(())
    }

    /// Grants a specific networking capability to an instance.
    pub async fn add_rule(&self, instance_id: &str, rule: FirewallRule) -> PlazaResult<()> {
        let mut rules = self.instance_rules.write().await;
        let instance = rules.entry(instance_id.to_string()).or_insert_with(Vec::new);
        instance.push(rule);
        Ok(())
    }

    /// Revokes all capabilities, reverting to default-deny
    pub async fn revoke_all(&self, instance_id: &str) -> PlazaResult<()> {
        let mut rules = self.instance_rules.write().await;
        if let Some(instance) = rules.get_mut(instance_id) {
            instance.clear();
        }
        Ok(())
    }

    /// Evaluates if a specific packet profile is allowed for a given instance.
    /// This is an abstract validation method used by packet filters (e.g., eBPF or Tap).
    pub async fn is_allowed(
        &self, 
        instance_id: &str, 
        direction: TrafficDirection, 
        protocol: Protocol, 
        port: u16, 
        remote_ip: Ipv4Addr
    ) -> bool {
        let rules_lock = self.instance_rules.read().await;
        
        let Some(rules) = rules_lock.get(instance_id) else {
            return false; // Instance not found means completely isolated
        };

        for rule in rules {
            if rule.direction != direction {
                continue;
            }
            
            if rule.protocol != Protocol::All && rule.protocol != protocol {
                continue;
            }

            if let Some(p) = rule.port {
                if p != port {
                    continue;
                }
            }

            if let Some(ip) = rule.remote_ip {
                if ip != remote_ip {
                    continue;
                }
            }

            // Rule matches! Allow packet.
            return true;
        }

        false // Default-deny fallback
    }
}
