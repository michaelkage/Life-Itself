use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::cmp::Reverse;
use sre_config::GameplayConfig;

use crate::WorldError;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum ServiceKind {
    Police,
    Fire,
    Medical,
    Rescue,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ServiceRole {
    PoliceOfficer,
    Firefighter,
    MedicalResponder,
    RescueTechnician,
}

impl ServiceRole {
    fn supports(self, kind: ServiceKind) -> bool {
        matches!(
            (self, kind),
            (Self::PoliceOfficer, ServiceKind::Police)
                | (Self::Firefighter, ServiceKind::Fire)
                | (Self::MedicalResponder, ServiceKind::Medical)
                | (Self::RescueTechnician, ServiceKind::Rescue)
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DispatchState {
    Pending,
    Assigned,
    EnRoute,
    OnScene,
    Resolved,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DispatchRequest {
    pub job_id: u64,
    pub kind: ServiceKind,
    pub incident_id: u64,
    pub location_id: u64,
    pub severity: u16,
    pub tick: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DispatchJob {
    pub id: u64,
    pub kind: ServiceKind,
    pub incident_id: u64,
    pub location_id: u64,
    pub severity: u16,
    pub created_tick: u64,
    pub assigned_actor: Option<u64>,
    pub state: DispatchState,
    pub updated_tick: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DispatchEvent {
    Created { job_id: u64, incident_id: u64, kind: ServiceKind },
    Assigned { job_id: u64, actor_id: u64 },
    EnRoute { job_id: u64, actor_id: u64 },
    Arrived { job_id: u64, actor_id: u64 },
    Resolved { job_id: u64, actor_id: u64 },
    Cancelled { job_id: u64 },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct DispatchQueue {
    jobs: BTreeMap<u64, DispatchJob>,
}

impl DispatchQueue {
    pub fn job(&self, id: u64) -> Option<&DispatchJob> {
        self.jobs.get(&id)
    }

    /// Pending incidents ordered by descending severity, then age, then stable ID.
    pub fn pending_priority_order(&self) -> Vec<&DispatchJob> {
        let mut pending: Vec<_> = self.jobs.values()
            .filter(|job| job.state == DispatchState::Pending)
            .collect();
        pending.sort_by_key(|job| (Reverse(job.severity), job.created_tick, job.id));
        pending
    }

    pub fn create(
        &mut self,
        config: &GameplayConfig,
        request: DispatchRequest,
    ) -> Result<DispatchEvent, WorldError> {
        let DispatchRequest { job_id, kind, incident_id, location_id, severity, tick } = request;
        if !config.enable_service_jobs || !config.enable_emergency_dispatch {
            return Err(WorldError::FeatureDisabled("emergency service jobs"));
        }
        if severity > 1000 {
            return Err(WorldError::InvalidValue);
        }
        if self.jobs.contains_key(&job_id) {
            return Err(WorldError::ConflictingIdentifier);
        }
        self.jobs.insert(job_id, DispatchJob {
            id: job_id, kind, incident_id, location_id, severity, created_tick: tick,
            assigned_actor: None, state: DispatchState::Pending, updated_tick: tick,
        });
        Ok(DispatchEvent::Created { job_id, incident_id, kind })
    }

    pub fn assign(
        &mut self,
        job_id: u64,
        actor_id: u64,
        role: ServiceRole,
        tick: u64,
    ) -> Result<DispatchEvent, WorldError> {
        let job = self.jobs.get_mut(&job_id).ok_or(WorldError::UnknownEntity(job_id))?;
        if job.state != DispatchState::Pending || !role.supports(job.kind) {
            return Err(WorldError::InvalidTransition);
        }
        job.assigned_actor = Some(actor_id);
        job.state = DispatchState::Assigned;
        job.updated_tick = tick;
        Ok(DispatchEvent::Assigned { job_id, actor_id })
    }

    pub fn advance(
        &mut self,
        job_id: u64,
        next: DispatchState,
        tick: u64,
    ) -> Result<DispatchEvent, WorldError> {
        let job = self.jobs.get_mut(&job_id).ok_or(WorldError::UnknownEntity(job_id))?;
        let actor_id = job.assigned_actor;
        let event = match (job.state, next, actor_id) {
            (DispatchState::Assigned, DispatchState::EnRoute, Some(actor_id)) => {
                job.state = next;
                DispatchEvent::EnRoute { job_id, actor_id }
            }
            (DispatchState::EnRoute, DispatchState::OnScene, Some(actor_id)) => {
                job.state = next;
                DispatchEvent::Arrived { job_id, actor_id }
            }
            (DispatchState::OnScene, DispatchState::Resolved, Some(actor_id)) => {
                job.state = next;
                DispatchEvent::Resolved { job_id, actor_id }
            }
            (DispatchState::Pending | DispatchState::Assigned, DispatchState::Cancelled, _) => {
                job.state = next;
                DispatchEvent::Cancelled { job_id }
            }
            _ => return Err(WorldError::InvalidTransition),
        };
        job.updated_tick = tick;
        Ok(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emergency_dispatch_enforces_role_and_state_transitions() {
        let config = GameplayConfig::default();
        let mut queue = DispatchQueue::default();
        queue.create(&config, DispatchRequest { job_id: 1, kind: ServiceKind::Medical, incident_id: 99, location_id: 7, severity: 800, tick: 10 }).unwrap();
        queue.create(&config, DispatchRequest { job_id: 2, kind: ServiceKind::Fire, incident_id: 100, location_id: 8, severity: 900, tick: 11 }).unwrap();
        assert_eq!(queue.pending_priority_order().iter().map(|job| job.id).collect::<Vec<_>>(), vec![2, 1]);
        assert_eq!(queue.assign(1, 5, ServiceRole::Firefighter, 11), Err(WorldError::InvalidTransition));
        queue.assign(1, 5, ServiceRole::MedicalResponder, 12).unwrap();
        queue.advance(1, DispatchState::EnRoute, 13).unwrap();
        queue.advance(1, DispatchState::OnScene, 20).unwrap();
        queue.advance(1, DispatchState::Resolved, 25).unwrap();
        assert_eq!(queue.job(1).unwrap().state, DispatchState::Resolved);
        assert_eq!(queue.advance(1, DispatchState::Cancelled, 26), Err(WorldError::InvalidTransition));
    }

    #[test]
    fn dispatch_feature_gates_are_enforced() {
        let config = GameplayConfig { enable_emergency_dispatch: false, ..GameplayConfig::default() };
        let mut queue = DispatchQueue::default();
        assert_eq!(queue.create(&config, DispatchRequest { job_id: 1, kind: ServiceKind::Police, incident_id: 2, location_id: 3, severity: 500, tick: 0 }),
            Err(WorldError::FeatureDisabled("emergency service jobs")));
    }
}
