//! Deterministic public institutions, employment, regulatory enforcement and
//! human wellbeing state for the Life Itself simulation.
//!
//! This crate records explicit world transitions. It does not dispatch NPCs to
//! jobs, infer crimes, diagnose mental illness, or silently punish businesses.
//! Hosts and higher-level planners supply observed events and explicit choices.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

macro_rules! id_type {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);
    };
}
id_type!(EmployerId);
id_type!(PersonId);
id_type!(RoleId);
id_type!(ShiftId);
id_type!(AgencyId);
id_type!(CaseId);
id_type!(EvidenceId);
id_type!(InstitutionEventId);

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum InstitutionError {
    #[error("identifier already exists")]
    DuplicateId,
    #[error("referenced institution, employer, role, person, shift, agency, or case does not exist")]
    UnknownEntity,
    #[error("entity is not in a state that permits this transition")]
    InvalidTransition,
    #[error("invalid name, interval, amount, or capacity")]
    InvalidValue,
    #[error("the funded position limit has been reached")]
    NoFundedPosition,
    #[error("the shift has no remaining capacity")]
    ShiftFull,
    #[error("employee and shift roles do not match")]
    RoleMismatch,
    #[error("the shift is not active at the supplied simulation tick")]
    ShiftNotActive,
    #[error("the shift assignment already exists")]
    DuplicateAssignment,
    #[error("the agency is not authorized for this action")]
    UnauthorizedAction,
    #[error("the case lacks the evidence required for this action")]
    InsufficientEvidence,
    #[error("evidence identifier was reused with different content")]
    ConflictingEvidence,
    #[error("event identifier was reused with different content")]
    ConflictingEvent,
    #[error("numeric arithmetic overflow")]
    ArithmeticOverflow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EmployerStatus { Operating, Insolvent, Closed }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EmploymentStatus { Active, Suspended, LaidOff, Resigned, Terminated }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct JobRole {
    pub id: RoleId,
    pub title: String,
    pub department: String,
    pub funded_positions: u32,
    pub active_positions: u32,
    pub hourly_wage_minor: u64,
    pub standard_weekly_minutes: u32,
}

impl JobRole {
    pub fn validate(&self) -> Result<(), InstitutionError> {
        if self.title.trim().is_empty() || self.department.trim().is_empty()
            || self.funded_positions < self.active_positions
            || self.standard_weekly_minutes == 0
            || self.standard_weekly_minutes > 10_080
        { return Err(InstitutionError::InvalidValue); }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Employer {
    pub id: EmployerId,
    pub name: String,
    pub status: EmployerStatus,
    pub roles: BTreeMap<RoleId, JobRole>,
    #[serde(default)]
    pub cash_reserve_minor: u64,
    #[serde(default)]
    pub revenue_per_period_minor: u64,
    #[serde(default)]
    pub operating_cost_per_period_minor: u64,
    #[serde(default)]
    pub last_settled_period: u64,
    #[serde(default)]
    pub last_period_events: Vec<WorkforceEvent>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Employee {
    pub person: PersonId,
    pub employer: EmployerId,
    pub role: RoleId,
    pub hired_tick: u64,
    pub status: EmploymentStatus,
    pub contracted_weekly_minutes: u32,
    pub assigned_shifts: BTreeSet<ShiftId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkShift {
    pub id: ShiftId,
    pub employer: EmployerId,
    pub role: RoleId,
    pub starts_at: u64,
    pub ends_at: u64,
    pub capacity: u32,
    pub assigned: BTreeSet<PersonId>,
    pub clocked_in: BTreeSet<PersonId>,
}

impl WorkShift {
    pub fn is_active_at(&self, tick: u64) -> bool {
        self.starts_at <= tick && tick < self.ends_at
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AttendanceRecord {
    pub event_id: InstitutionEventId,
    pub shift: ShiftId,
    pub person: PersonId,
    pub employer: EmployerId,
    pub role: RoleId,
    pub tick: u64,
    pub worked_minutes: u32,
    pub hourly_wage_minor: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WorkforceEvent {
    EmployerRegistered { employer: EmployerId },
    Hired { employer: EmployerId, person: PersonId, role: RoleId, tick: u64 },
    ShiftCreated { shift: ShiftId, employer: EmployerId, role: RoleId },
    ShiftAssigned { shift: ShiftId, person: PersonId },
    ClockedIn { shift: ShiftId, person: PersonId, tick: u64 },
    ClockedOut { shift: ShiftId, person: PersonId, tick: u64 },
    AttendanceRecorded { attendance: AttendanceRecord },
    LaidOff { employer: EmployerId, person: PersonId, role: RoleId, tick: u64, reason: String },
    EmployerClosed { employer: EmployerId, tick: u64 },
    PeriodSettled {
        employer: EmployerId, period: u64, revenue_minor: u64,
        operating_cost_minor: u64, payroll_minor: u64, reserve_minor: u64, insolvent: bool,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkforceState {
    employers: BTreeMap<EmployerId, Employer>,
    employees: BTreeMap<PersonId, Employee>,
    shifts: BTreeMap<ShiftId, WorkShift>,
    processed_events: BTreeSet<InstitutionEventId>,
    #[serde(default)]
    attendance: BTreeMap<InstitutionEventId, AttendanceRecord>,
}

impl WorkforceState {
    pub fn employer(&self, id: EmployerId) -> Option<&Employer> { self.employers.get(&id) }
    pub fn employee(&self, id: PersonId) -> Option<&Employee> { self.employees.get(&id) }
    pub fn shift(&self, id: ShiftId) -> Option<&WorkShift> { self.shifts.get(&id) }
    pub fn employers(&self) -> impl Iterator<Item = &Employer> { self.employers.values() }
    pub fn employees(&self) -> impl Iterator<Item = &Employee> { self.employees.values() }
    pub fn shifts(&self) -> impl Iterator<Item = &WorkShift> { self.shifts.values() }

    pub fn register_employer(&mut self, employer: Employer) -> Result<WorkforceEvent, InstitutionError> {
        if employer.name.trim().is_empty() || employer.roles.values().any(|r| r.validate().is_err() || r.active_positions != 0)
            || employer.roles.iter().any(|(id, role)| *id != role.id)
        { return Err(InstitutionError::InvalidValue); }
        if self.employers.contains_key(&employer.id) { return Err(InstitutionError::DuplicateId); }
        let id = employer.id;
        self.employers.insert(id, employer);
        Ok(WorkforceEvent::EmployerRegistered { employer: id })
    }

    pub fn hire(
        &mut self, employer_id: EmployerId, person: PersonId, role_id: RoleId,
        hired_tick: u64, contracted_weekly_minutes: u32,
    ) -> Result<WorkforceEvent, InstitutionError> {
        if self.employees.contains_key(&person) { return Err(InstitutionError::DuplicateId); }
        let employer = self.employers.get_mut(&employer_id).ok_or(InstitutionError::UnknownEntity)?;
        if employer.status != EmployerStatus::Operating { return Err(InstitutionError::InvalidTransition); }
        let role = employer.roles.get_mut(&role_id).ok_or(InstitutionError::UnknownEntity)?;
        if role.active_positions >= role.funded_positions { return Err(InstitutionError::NoFundedPosition); }
        if contracted_weekly_minutes == 0 || contracted_weekly_minutes > 10_080 {
            return Err(InstitutionError::InvalidValue);
        }
        role.active_positions = role.active_positions.checked_add(1).ok_or(InstitutionError::ArithmeticOverflow)?;
        self.employees.insert(person, Employee {
            person, employer: employer_id, role: role_id, hired_tick, status: EmploymentStatus::Active,
            contracted_weekly_minutes, assigned_shifts: BTreeSet::new(),
        });
        Ok(WorkforceEvent::Hired { employer: employer_id, person, role: role_id, tick: hired_tick })
    }

    pub fn create_shift(&mut self, shift: WorkShift) -> Result<WorkforceEvent, InstitutionError> {
        if shift.starts_at >= shift.ends_at || shift.capacity == 0 || !shift.assigned.is_empty()
            || !shift.clocked_in.is_empty() || self.shifts.contains_key(&shift.id)
        { return Err(if self.shifts.contains_key(&shift.id) { InstitutionError::DuplicateId } else { InstitutionError::InvalidValue }); }
        let employer = self.employers.get(&shift.employer).ok_or(InstitutionError::UnknownEntity)?;
        if employer.status != EmployerStatus::Operating || !employer.roles.contains_key(&shift.role) {
            return Err(InstitutionError::InvalidTransition);
        }
        let id = shift.id; let employer_id = shift.employer; let role = shift.role;
        self.shifts.insert(id, shift);
        Ok(WorkforceEvent::ShiftCreated { shift: id, employer: employer_id, role })
    }

    pub fn assign_shift(&mut self, shift_id: ShiftId, person: PersonId) -> Result<WorkforceEvent, InstitutionError> {
        let (employer_id, role_id, status, assigned_shifts) = {
            let employee = self.employees.get(&person).ok_or(InstitutionError::UnknownEntity)?;
            (employee.employer, employee.role, employee.status, employee.assigned_shifts.clone())
        };
        if status != EmploymentStatus::Active { return Err(InstitutionError::InvalidTransition); }
        let requested = self.shifts.get(&shift_id).ok_or(InstitutionError::UnknownEntity)?;
        if requested.employer != employer_id || requested.role != role_id { return Err(InstitutionError::RoleMismatch); }
        if requested.assigned.contains(&person) { return Err(InstitutionError::DuplicateAssignment); }
        if requested.assigned.len() >= requested.capacity as usize { return Err(InstitutionError::ShiftFull); }
        let overlaps = assigned_shifts.iter().filter_map(|id| self.shifts.get(id)).any(|existing| {
            requested.starts_at < existing.ends_at && existing.starts_at < requested.ends_at
        });
        if overlaps { return Err(InstitutionError::InvalidTransition); }
        self.shifts.get_mut(&shift_id).expect("shift validated").assigned.insert(person);
        self.employees.get_mut(&person).expect("employee validated").assigned_shifts.insert(shift_id);
        Ok(WorkforceEvent::ShiftAssigned { shift: shift_id, person })
    }

    pub fn clock_in(&mut self, shift_id: ShiftId, person: PersonId, tick: u64) -> Result<WorkforceEvent, InstitutionError> {
        let employee = self.employees.get(&person).ok_or(InstitutionError::UnknownEntity)?;
        if employee.status != EmploymentStatus::Active { return Err(InstitutionError::InvalidTransition); }
        let shift = self.shifts.get_mut(&shift_id).ok_or(InstitutionError::UnknownEntity)?;
        if !shift.assigned.contains(&person) { return Err(InstitutionError::InvalidTransition); }
        if !shift.is_active_at(tick) { return Err(InstitutionError::ShiftNotActive); }
        if !shift.clocked_in.insert(person) { return Err(InstitutionError::DuplicateAssignment); }
        Ok(WorkforceEvent::ClockedIn { shift: shift_id, person, tick })
    }

    pub fn clock_out(&mut self, shift_id: ShiftId, person: PersonId, tick: u64) -> Result<WorkforceEvent, InstitutionError> {
        let shift = self.shifts.get_mut(&shift_id).ok_or(InstitutionError::UnknownEntity)?;
        if tick < shift.starts_at || !shift.clocked_in.remove(&person) {
            return Err(InstitutionError::InvalidTransition);
        }
        Ok(WorkforceEvent::ClockedOut { shift: shift_id, person, tick })
    }

    /// Clocks an assigned employee out using host-confirmed worked minutes.
    /// The attendance event ID is the stable wage-accrual identity.
    pub fn record_attendance(
        &mut self,
        event_id: InstitutionEventId,
        shift_id: ShiftId,
        person: PersonId,
        tick: u64,
        worked_minutes: u32,
    ) -> Result<(AttendanceRecord, Vec<WorkforceEvent>), InstitutionError> {
        if event_id.0 == 0 || worked_minutes == 0 {
            return Err(InstitutionError::InvalidValue);
        }
        if let Some(previous) = self.attendance.get(&event_id) {
            return if previous.shift == shift_id && previous.person == person
                && previous.tick == tick && previous.worked_minutes == worked_minutes {
                Ok((previous.clone(), vec![WorkforceEvent::AttendanceRecorded {
                    attendance: previous.clone(),
                }]))
            } else {
                Err(InstitutionError::ConflictingEvent)
            };
        }
        let shift = self.shifts.get(&shift_id).ok_or(InstitutionError::UnknownEntity)?;
        let employee = self.employees.get(&person).ok_or(InstitutionError::UnknownEntity)?;
        if employee.status != EmploymentStatus::Active
            || shift.employer != employee.employer || shift.role != employee.role
            || !shift.assigned.contains(&person) || !shift.clocked_in.contains(&person)
            || tick < shift.starts_at
        {
            return Err(InstitutionError::InvalidTransition);
        }
        let employer = self.employers.get(&employee.employer)
            .ok_or(InstitutionError::UnknownEntity)?;
        let role = employer.roles.get(&employee.role)
            .ok_or(InstitutionError::UnknownEntity)?;
        let attendance = AttendanceRecord {
            event_id, shift: shift_id, person, employer: employee.employer,
            role: employee.role, tick, worked_minutes,
            hourly_wage_minor: role.hourly_wage_minor,
        };
        let mut staged = self.clone();
        let clock_out = staged.clock_out(shift_id, person, tick)?;
        staged.attendance.insert(event_id, attendance.clone());
        let events = vec![
            clock_out,
            WorkforceEvent::AttendanceRecorded { attendance: attendance.clone() },
        ];
        *self = staged;
        Ok((attendance, events))
    }

    pub fn attendance(&self, event_id: InstitutionEventId) -> Option<&AttendanceRecord> {
        self.attendance.get(&event_id)
    }

    /// Reduces funded headcount and lays off the most recently hired active
    /// employees first. Selection is deterministic and the decision is explicit.
    pub fn cut_positions(
        &mut self, employer_id: EmployerId, role_id: RoleId, count: u32,
        reason: &str, tick: u64,
    ) -> Result<Vec<WorkforceEvent>, InstitutionError> {
        if count == 0 || reason.trim().is_empty() { return Err(InstitutionError::InvalidValue); }
        let employer = self.employers.get_mut(&employer_id).ok_or(InstitutionError::UnknownEntity)?;
        let role = employer.roles.get_mut(&role_id).ok_or(InstitutionError::UnknownEntity)?;
        if count > role.active_positions { return Err(InstitutionError::InvalidValue); }
        let mut candidates: Vec<_> = self.employees.values()
            .filter(|e| e.employer == employer_id && e.role == role_id && e.status == EmploymentStatus::Active)
            .map(|e| (e.hired_tick, e.person)).collect();
        candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        if candidates.len() < count as usize { return Err(InstitutionError::InvalidTransition); }
        let selected: Vec<_> = candidates.into_iter().take(count as usize).collect();
        role.funded_positions = role.funded_positions.checked_sub(count).ok_or(InstitutionError::ArithmeticOverflow)?;
        role.active_positions = role.active_positions.checked_sub(count).ok_or(InstitutionError::ArithmeticOverflow)?;
        let mut events = Vec::with_capacity(selected.len());
        for (_, person) in selected {
            let employee = self.employees.get_mut(&person).expect("candidate came from employee registry");
            employee.status = EmploymentStatus::LaidOff;
            for shift_id in std::mem::take(&mut employee.assigned_shifts) {
                if let Some(shift) = self.shifts.get_mut(&shift_id) {
                    shift.assigned.remove(&person);
                    shift.clocked_in.remove(&person);
                }
            }
            events.push(WorkforceEvent::LaidOff {
                employer: employer_id, person, role: role_id, tick, reason: reason.to_owned(),
            });
        }
        Ok(events)
    }

    pub fn close_employer(&mut self, employer_id: EmployerId, tick: u64) -> Result<Vec<WorkforceEvent>, InstitutionError> {
        let employer = self.employers.get_mut(&employer_id).ok_or(InstitutionError::UnknownEntity)?;
        if employer.status == EmployerStatus::Closed { return Err(InstitutionError::InvalidTransition); }
        employer.status = EmployerStatus::Closed;
        let roles: Vec<_> = employer.roles.values().map(|r| (r.id, r.active_positions)).collect();
        let mut events = Vec::new();
        for (role, count) in roles {
            if count > 0 {
                events.extend(self.cut_positions(employer_id, role, count, "employer_closed", tick)?);
            }
        }
        events.push(WorkforceEvent::EmployerClosed { employer: employer_id, tick });
        Ok(events)
    }

    pub fn fund_positions(
        &mut self, employer_id: EmployerId, role_id: RoleId, funded_positions: u32,
    ) -> Result<(), InstitutionError> {
        let employer = self.employers.get_mut(&employer_id).ok_or(InstitutionError::UnknownEntity)?;
        let role = employer.roles.get_mut(&role_id).ok_or(InstitutionError::UnknownEntity)?;
        if funded_positions < role.active_positions { return Err(InstitutionError::InvalidValue); }
        role.funded_positions = funded_positions;
        Ok(())
    }

    /// Reconciles the employer's period inputs from its authoritative treasury
    /// and classified ledger cash-flow events before solvency is evaluated.
    pub fn reconcile_financial_position(
        &mut self,
        employer_id: EmployerId,
        opening_reserve_minor: u64,
        period_inflows_minor: u64,
        period_operating_cost_minor: u64,
    ) -> Result<(), InstitutionError> {
        let employer = self.employers.get_mut(&employer_id).ok_or(InstitutionError::UnknownEntity)?;
        if employer.status == EmployerStatus::Closed {
            return Err(InstitutionError::InvalidTransition);
        }
        employer.cash_reserve_minor = opening_reserve_minor;
        employer.revenue_per_period_minor = period_inflows_minor;
        employer.operating_cost_per_period_minor = period_operating_cost_minor;
        Ok(())
    }

    pub fn update_financials(
        &mut self, employer_id: EmployerId, revenue_per_period_minor: u64,
        operating_cost_per_period_minor: u64,
    ) -> Result<(), InstitutionError> {
        let employer = self.employers.get_mut(&employer_id).ok_or(InstitutionError::UnknownEntity)?;
        if employer.status == EmployerStatus::Closed { return Err(InstitutionError::InvalidTransition); }
        employer.revenue_per_period_minor = revenue_per_period_minor;
        employer.operating_cost_per_period_minor = operating_cost_per_period_minor;
        Ok(())
    }

    fn payroll_for(&self, employer_id: EmployerId) -> Result<u64, InstitutionError> {
        let employer = self.employers.get(&employer_id).ok_or(InstitutionError::UnknownEntity)?;
        let mut total = 0_u128;
        for role in employer.roles.values() {
            let per_position = u128::from(role.hourly_wage_minor)
                .checked_mul(u128::from(role.standard_weekly_minutes))
                .ok_or(InstitutionError::ArithmeticOverflow)? / 60;
            total = total.checked_add(per_position * u128::from(role.active_positions))
                .ok_or(InstitutionError::ArithmeticOverflow)?;
        }
        u64::try_from(total).map_err(|_| InstitutionError::ArithmeticOverflow)
    }

    /// Settles one explicit simulation period. If revenue plus reserves cannot
    /// cover operating costs and payroll, positions are cut deterministically.
    pub fn settle_period(
        &mut self, employer_id: EmployerId, period: u64, tick: u64,
    ) -> Result<Vec<WorkforceEvent>, InstitutionError> {
        let mut staged = self.clone();
        let employer = staged.employers.get(&employer_id).ok_or(InstitutionError::UnknownEntity)?;
        if employer.status == EmployerStatus::Closed || period < employer.last_settled_period {
            return Err(InstitutionError::InvalidTransition);
        }
        if period == employer.last_settled_period && !employer.last_period_events.is_empty() {
            return Ok(employer.last_period_events.clone());
        }
        let revenue = employer.revenue_per_period_minor;
        let operating_cost = employer.operating_cost_per_period_minor;
        let available = employer.cash_reserve_minor.checked_add(revenue)
            .ok_or(InstitutionError::ArithmeticOverflow)?;
        let mut payroll = staged.payroll_for(employer_id)?;
        let affordable_payroll = available.saturating_sub(operating_cost);
        let mut events = Vec::new();

        while payroll > affordable_payroll {
            let employer = staged.employers.get(&employer_id).ok_or(InstitutionError::UnknownEntity)?;
            let mut roles: Vec<_> = employer.roles.values()
                .filter(|role| role.active_positions > 0)
                .map(|role| {
                    let saving = u128::from(role.hourly_wage_minor)
                        * u128::from(role.standard_weekly_minutes) / 60;
                    (saving, role.id)
                }).collect();
            roles.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            let Some((_, role_id)) = roles.first().copied() else { break; };
            events.extend(staged.cut_positions(
                employer_id, role_id, 1, "period_payroll_shortfall", tick,
            )?);
            payroll = staged.payroll_for(employer_id)?;
        }

        let total_cost = operating_cost.checked_add(payroll);
        let insolvent = total_cost.is_none_or(|cost| available < cost);
        let reserve = match total_cost {
            Some(cost) if available >= cost => available - cost,
            _ => 0,
        };
        let employer = staged.employers.get_mut(&employer_id).ok_or(InstitutionError::UnknownEntity)?;
        employer.cash_reserve_minor = reserve;
        employer.last_settled_period = period;
        employer.status = if insolvent { EmployerStatus::Insolvent } else { EmployerStatus::Operating };
        events.push(WorkforceEvent::PeriodSettled {
            employer: employer_id, period, revenue_minor: revenue, operating_cost_minor: operating_cost,
            payroll_minor: payroll, reserve_minor: reserve, insolvent,
        });
        staged.employers.get_mut(&employer_id).expect("employer validated").last_period_events = events.clone();
        *self = staged;
        Ok(events)
    }

    pub fn active_shift_count(&self, role: RoleId, tick: u64) -> usize {
        self.shifts.values().filter(|s| s.role == role && s.is_active_at(tick)).count()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum AgencyKind { Police, Nafdac, EnvironmentalProtection, FireService, TrafficAuthority, PublicHealth, LabourInspectorate }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Agency {
    pub id: AgencyId,
    pub name: String,
    pub kind: AgencyKind,
    pub jurisdiction: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CaseEvidence {
    pub id: EvidenceId,
    pub source: String,
    pub description: String,
    pub observed_tick: u64,
    pub strength_milli: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CaseStatus { Open, Investigating, NoticeIssued, Arrested, Charged, Closed }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EnforcementActionKind {
    InvestigationStarted,
    StopAndQuestion,
    Inspection,
    SampleCollected,
    ComplianceNotice,
    ProductRecall,
    GoodsSeized,
    FacilitySuspended,
    Arrest,
    ChargeFiled,
    CaseClosed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnforcementAction {
    pub action_id: InstitutionEventId,
    pub kind: EnforcementActionKind,
    pub tick: u64,
    pub rationale: String,
    pub authority_reference: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnforcementCase {
    pub id: CaseId,
    pub agency: AgencyId,
    pub subject: String,
    pub opened_tick: u64,
    pub status: CaseStatus,
    pub evidence: BTreeMap<EvidenceId, CaseEvidence>,
    pub actions: Vec<EnforcementAction>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EnforcementEvent {
    AgencyRegistered { agency: AgencyId, kind: AgencyKind },
    CaseOpened { case: CaseId, agency: AgencyId, subject: String, tick: u64 },
    EvidenceRecorded { case: CaseId, evidence: EvidenceId, tick: u64 },
    ActionRecorded { case: CaseId, action: EnforcementActionKind, tick: u64 },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnforcementState {
    agencies: BTreeMap<AgencyId, Agency>,
    cases: BTreeMap<CaseId, EnforcementCase>,
    processed_actions: BTreeMap<InstitutionEventId, (CaseId, EnforcementAction)>,
}

impl EnforcementState {
    pub fn agency(&self, id: AgencyId) -> Option<&Agency> { self.agencies.get(&id) }
    pub fn case(&self, id: CaseId) -> Option<&EnforcementCase> { self.cases.get(&id) }
    pub fn cases(&self) -> impl Iterator<Item = &EnforcementCase> { self.cases.values() }

    pub fn register_agency(&mut self, agency: Agency) -> Result<EnforcementEvent, InstitutionError> {
        if agency.name.trim().is_empty() || agency.jurisdiction.trim().is_empty() { return Err(InstitutionError::InvalidValue); }
        if self.agencies.contains_key(&agency.id) { return Err(InstitutionError::DuplicateId); }
        let event = EnforcementEvent::AgencyRegistered { agency: agency.id, kind: agency.kind };
        self.agencies.insert(agency.id, agency);
        Ok(event)
    }

    pub fn open_case(
        &mut self, id: CaseId, agency_id: AgencyId, subject: impl Into<String>, tick: u64,
    ) -> Result<EnforcementEvent, InstitutionError> {
        if !self.agencies.contains_key(&agency_id) { return Err(InstitutionError::UnknownEntity); }
        let subject = subject.into();
        if subject.trim().is_empty() { return Err(InstitutionError::InvalidValue); }
        if self.cases.contains_key(&id) { return Err(InstitutionError::DuplicateId); }
        self.cases.insert(id, EnforcementCase {
            id, agency: agency_id, subject: subject.clone(), opened_tick: tick,
            status: CaseStatus::Open, evidence: BTreeMap::new(), actions: Vec::new(),
        });
        Ok(EnforcementEvent::CaseOpened { case: id, agency: agency_id, subject, tick })
    }

    pub fn record_evidence(&mut self, case_id: CaseId, evidence: CaseEvidence) -> Result<EnforcementEvent, InstitutionError> {
        let case = self.cases.get_mut(&case_id).ok_or(InstitutionError::UnknownEntity)?;
        if case.status == CaseStatus::Closed || evidence.source.trim().is_empty()
            || evidence.description.trim().is_empty() || evidence.strength_milli > 1_000
        { return Err(InstitutionError::InvalidValue); }
        if let Some(previous) = case.evidence.get(&evidence.id) {
            return if previous == &evidence {
                Ok(EnforcementEvent::EvidenceRecorded { case: case_id, evidence: evidence.id, tick: evidence.observed_tick })
            } else { Err(InstitutionError::ConflictingEvidence) };
        }
        let id = evidence.id; let tick = evidence.observed_tick;
        case.evidence.insert(id, evidence);
        Ok(EnforcementEvent::EvidenceRecorded { case: case_id, evidence: id, tick })
    }

    pub fn record_action(&mut self, case_id: CaseId, action: EnforcementAction) -> Result<EnforcementEvent, InstitutionError> {
        if let Some((previous_case, previous)) = self.processed_actions.get(&action.action_id) {
            return if *previous_case == case_id && previous == &action {
                Ok(EnforcementEvent::ActionRecorded { case: case_id, action: action.kind.clone(), tick: action.tick })
            } else { Err(InstitutionError::ConflictingEvent) };
        }
        let case = self.cases.get_mut(&case_id).ok_or(InstitutionError::UnknownEntity)?;
        if case.status == CaseStatus::Closed || action.rationale.trim().is_empty()
            || action.tick < case.opened_tick
            || case.actions.last().is_some_and(|previous| action.tick < previous.tick)
        { return Err(InstitutionError::InvalidTransition); }
        let agency = self.agencies.get(&case.agency).ok_or(InstitutionError::UnknownEntity)?;
        let evidence_strength: u32 = case.evidence.values().fold(0, |total, evidence| total.saturating_add(u32::from(evidence.strength_milli)));
        let authorized = match action.kind {
            EnforcementActionKind::InvestigationStarted | EnforcementActionKind::StopAndQuestion =>
                agency.kind == AgencyKind::Police,
            EnforcementActionKind::Inspection | EnforcementActionKind::SampleCollected =>
                matches!(agency.kind, AgencyKind::Nafdac | AgencyKind::EnvironmentalProtection | AgencyKind::PublicHealth | AgencyKind::LabourInspectorate),
            EnforcementActionKind::ComplianceNotice | EnforcementActionKind::ProductRecall
            | EnforcementActionKind::GoodsSeized | EnforcementActionKind::FacilitySuspended =>
                matches!(agency.kind, AgencyKind::Nafdac | AgencyKind::EnvironmentalProtection | AgencyKind::PublicHealth | AgencyKind::LabourInspectorate),
            EnforcementActionKind::Arrest | EnforcementActionKind::ChargeFiled =>
                agency.kind == AgencyKind::Police,
            EnforcementActionKind::CaseClosed => true,
        };
        if !authorized { return Err(InstitutionError::UnauthorizedAction); }
        match action.kind {
            EnforcementActionKind::Arrest if case.status != CaseStatus::Investigating =>
                return Err(InstitutionError::InvalidTransition),
            EnforcementActionKind::Arrest if evidence_strength < 500 => return Err(InstitutionError::InsufficientEvidence),
            EnforcementActionKind::ChargeFiled if evidence_strength < 700 || case.status != CaseStatus::Arrested =>
                return Err(InstitutionError::InsufficientEvidence),
            EnforcementActionKind::ProductRecall | EnforcementActionKind::GoodsSeized
                | EnforcementActionKind::FacilitySuspended | EnforcementActionKind::ComplianceNotice
                if evidence_strength < 400 => return Err(InstitutionError::InsufficientEvidence),
            _ => {}
        }
        match action.kind {
            EnforcementActionKind::InvestigationStarted => case.status = CaseStatus::Investigating,
            EnforcementActionKind::ComplianceNotice | EnforcementActionKind::ProductRecall
            | EnforcementActionKind::GoodsSeized | EnforcementActionKind::FacilitySuspended => case.status = CaseStatus::NoticeIssued,
            EnforcementActionKind::Arrest => case.status = CaseStatus::Arrested,
            EnforcementActionKind::ChargeFiled => case.status = CaseStatus::Charged,
            EnforcementActionKind::CaseClosed => case.status = CaseStatus::Closed,
            _ => {}
        }
        let event = EnforcementEvent::ActionRecorded { case: case_id, action: action.kind.clone(), tick: action.tick };
        case.actions.push(action.clone());
        self.processed_actions.insert(action.action_id, (case_id, action));
        Ok(event)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PressureSource { JobLoss, ShiftOverload, WorkplaceHazard, FinancialShock, ViolenceExposure, Bereavement, SocialSupport, Rest }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WellbeingBand { Stable, Strained, BurnoutRisk, AcuteDistress }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WellbeingRecord {
    pub person: PersonId,
    pub stress_milli: u16,
    pub exhaustion_milli: u16,
    pub last_event_tick: u64,
    pub band: WellbeingBand,
}

impl WellbeingRecord {
    pub fn assess(person: PersonId, stress_milli: u16, exhaustion_milli: u16, tick: u64) -> Self {
        let band = if stress_milli >= 850 || exhaustion_milli >= 900 {
            WellbeingBand::AcuteDistress
        } else if stress_milli >= 700 || exhaustion_milli >= 750 {
            WellbeingBand::BurnoutRisk
        } else if stress_milli >= 400 || exhaustion_milli >= 500 {
            WellbeingBand::Strained
        } else { WellbeingBand::Stable };
        Self { person, stress_milli, exhaustion_milli, last_event_tick: tick, band }
    }

    /// Bounded planning signals for downstream NPC decision systems. These are
    /// behavioural pressures, not clinical diagnoses or forced action choices.
    pub fn behavior_signal(&self) -> WellbeingBehaviorSignal {
        let stress = u32::from(self.stress_milli);
        let exhaustion = u32::from(self.exhaustion_milli);
        WellbeingBehaviorSignal {
            person: self.person,
            sampled_tick: self.last_event_tick,
            attention_disruption_milli: ((stress * 35 + exhaustion * 65) / 100) as u16,
            social_withdrawal_milli: ((stress * 80 + exhaustion * 20) / 100) as u16,
            work_reliability_penalty_milli: ((stress * 30 + exhaustion * 70) / 100) as u16,
            acute_distress: self.band == WellbeingBand::AcuteDistress,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WellbeingBehaviorSignal {
    pub person: PersonId,
    pub sampled_tick: u64,
    pub attention_disruption_milli: u16,
    pub social_withdrawal_milli: u16,
    pub work_reliability_penalty_milli: u16,
    pub acute_distress: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PressureEvent {
    pub id: InstitutionEventId,
    pub person: PersonId,
    pub source: PressureSource,
    /// Signed changes: positive increases pressure; negative is explicit relief.
    pub stress_delta_milli: i16,
    pub exhaustion_delta_milli: i16,
    pub tick: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WellbeingEvent {
    pub event: PressureEvent,
    pub resulting_record: WellbeingRecord,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct WellbeingState {
    records: BTreeMap<PersonId, WellbeingRecord>,
    processed: BTreeMap<InstitutionEventId, (PressureEvent, WellbeingRecord)>,
}

impl WellbeingState {
    pub fn record(&self, person: PersonId) -> WellbeingRecord {
        self.records.get(&person).cloned().unwrap_or_else(|| WellbeingRecord::assess(person, 0, 0, 0))
    }

    pub fn behavior_signal(&self, person: PersonId) -> WellbeingBehaviorSignal {
        self.record(person).behavior_signal()
    }

    pub fn apply(&mut self, event: PressureEvent) -> Result<WellbeingEvent, InstitutionError> {
        if event.stress_delta_milli.unsigned_abs() > 1_000 || event.exhaustion_delta_milli.unsigned_abs() > 1_000 {
            return Err(InstitutionError::InvalidValue);
        }
        if let Some((previous, resulting_record)) = self.processed.get(&event.id) {
            if previous != &event { return Err(InstitutionError::ConflictingEvent); }
            return Ok(WellbeingEvent { event, resulting_record: resulting_record.clone() });
        }
        let old = self.record(event.person);
        if event.tick < old.last_event_tick { return Err(InstitutionError::InvalidTransition); }
        let stress = (i32::from(old.stress_milli) + i32::from(event.stress_delta_milli)).clamp(0, 1_000) as u16;
        let exhaustion = (i32::from(old.exhaustion_milli) + i32::from(event.exhaustion_delta_milli)).clamp(0, 1_000) as u16;
        let record = WellbeingRecord::assess(event.person, stress, exhaustion, event.tick.max(old.last_event_tick));
        self.records.insert(event.person, record.clone());
        self.processed.insert(event.id, (event.clone(), record.clone()));
        Ok(WellbeingEvent { event, resulting_record: record })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct InstitutionState {
    pub workforce: WorkforceState,
    pub enforcement: EnforcementState,
    pub wellbeing: WellbeingState,
}

impl InstitutionState {
    /// Applies the employment shock to every person selected by an explicit
    /// headcount reduction. The caller provides an event-ID range for replay-safe
    /// wellbeing consequences; no stress or diagnosis is invented elsewhere.
    fn attach_layoff_pressure(
        &mut self, workforce_events: &[WorkforceEvent], tick: u64,
        first_wellbeing_event_id: InstitutionEventId,
    ) -> Result<Vec<WellbeingEvent>, InstitutionError> {
        let layoffs: Vec<_> = workforce_events.iter().filter_map(|event| {
            if let WorkforceEvent::LaidOff { person, .. } = event { Some(*person) } else { None }
        }).collect();
        let mut wellbeing_events = Vec::with_capacity(layoffs.len());
        for (index, person) in layoffs.into_iter().enumerate() {
            let id = InstitutionEventId(first_wellbeing_event_id.0.checked_add(index as u64)
                .ok_or(InstitutionError::ArithmeticOverflow)?);
            wellbeing_events.push(self.wellbeing.apply(PressureEvent {
                id, person, source: PressureSource::JobLoss,
                stress_delta_milli: 180, exhaustion_delta_milli: 80, tick,
            })?);
        }
        Ok(wellbeing_events)
    }

    pub fn cut_positions(
        &mut self, employer: EmployerId, role: RoleId, count: u32, reason: &str,
        tick: u64, first_wellbeing_event_id: InstitutionEventId,
    ) -> Result<(Vec<WorkforceEvent>, Vec<WellbeingEvent>), InstitutionError> {
        let mut staged = self.clone();
        let workforce_events = staged.workforce.cut_positions(employer, role, count, reason, tick)?;
        let wellbeing_events = staged.attach_layoff_pressure(&workforce_events, tick, first_wellbeing_event_id)?;
        *self = staged;
        Ok((workforce_events, wellbeing_events))
    }

    pub fn settle_employer_period(
        &mut self, employer: EmployerId, period: u64, tick: u64,
        first_wellbeing_event_id: InstitutionEventId,
    ) -> Result<(Vec<WorkforceEvent>, Vec<WellbeingEvent>), InstitutionError> {
        let mut staged = self.clone();
        let workforce_events = staged.workforce.settle_period(employer, period, tick)?;
        let wellbeing_events = staged.attach_layoff_pressure(&workforce_events, tick, first_wellbeing_event_id)?;
        *self = staged;
        Ok((workforce_events, wellbeing_events))
    }

    pub fn close_employer(
        &mut self, employer: EmployerId, tick: u64,
        first_wellbeing_event_id: InstitutionEventId,
    ) -> Result<(Vec<WorkforceEvent>, Vec<WellbeingEvent>), InstitutionError> {
        let mut staged = self.clone();
        let workforce_events = staged.workforce.close_employer(employer, tick)?;
        let wellbeing_events = staged.attach_layoff_pressure(&workforce_events, tick, first_wellbeing_event_id)?;
        *self = staged;
        Ok((workforce_events, wellbeing_events))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum InstitutionEvent {
    Workforce(WorkforceEvent),
    Enforcement(EnforcementEvent),
    Wellbeing(WellbeingEvent),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn employer() -> Employer {
        let role = JobRole {
            id: RoleId(10), title: "Production operator".into(), department: "Manufacturing".into(),
            funded_positions: 3, active_positions: 0, hourly_wage_minor: 250_000,
            standard_weekly_minutes: 2_400,
        };
        Employer { id: EmployerId(1), name: "Lagos Foods Ltd".into(), status: EmployerStatus::Operating,
            roles: BTreeMap::from([(role.id, role)]), cash_reserve_minor: 0,
            revenue_per_period_minor: 0, operating_cost_per_period_minor: 0, last_settled_period: 0, last_period_events: Vec::new() }
    }

    #[test]
    fn one_employee_cannot_be_assigned_overlapping_shifts() {
        let mut state = WorkforceState::default();
        state.register_employer(employer()).unwrap();
        state.hire(EmployerId(1), PersonId(1), RoleId(10), 1, 2_400).unwrap();
        for (id, starts_at, ends_at) in [(1, 100, 200), (2, 150, 250)] {
            state.create_shift(WorkShift { id: ShiftId(id), employer: EmployerId(1), role: RoleId(10),
                starts_at, ends_at, capacity: 2, assigned: BTreeSet::new(), clocked_in: BTreeSet::new() }).unwrap();
        }
        state.assign_shift(ShiftId(1), PersonId(1)).unwrap();
        assert_eq!(state.assign_shift(ShiftId(2), PersonId(1)), Err(InstitutionError::InvalidTransition));
    }

    #[test]
    fn identical_action_id_cannot_be_replayed_against_another_case() {
        let mut state = EnforcementState::default();
        state.register_agency(Agency { id: AgencyId(9), name: "Lagos Police".into(),
            kind: AgencyKind::Police, jurisdiction: "Lagos".into() }).unwrap();
        state.open_case(CaseId(9), AgencyId(9), "subject A", 1).unwrap();
        state.open_case(CaseId(10), AgencyId(9), "subject B", 1).unwrap();
        let action = EnforcementAction { action_id: InstitutionEventId(99),
            kind: EnforcementActionKind::InvestigationStarted, tick: 2,
            rationale: "Evidence review opened".into(), authority_reference: None };
        state.record_action(CaseId(9), action.clone()).unwrap();
        assert_eq!(state.record_action(CaseId(10), action), Err(InstitutionError::ConflictingEvent));
        assert!(state.case(CaseId(10)).unwrap().actions.is_empty());
    }

    #[test]
    fn shift_capacity_and_clocking_are_explicit_and_time_validated() {
        let mut state = WorkforceState::default();
        state.register_employer(employer()).unwrap();
        state.hire(EmployerId(1), PersonId(1), RoleId(10), 1, 2_400).unwrap();
        state.hire(EmployerId(1), PersonId(2), RoleId(10), 2, 2_400).unwrap();
        state.create_shift(WorkShift { id: ShiftId(1), employer: EmployerId(1), role: RoleId(10),
            starts_at: 100, ends_at: 200, capacity: 1, assigned: BTreeSet::new(), clocked_in: BTreeSet::new() }).unwrap();
        state.assign_shift(ShiftId(1), PersonId(1)).unwrap();
        assert_eq!(state.assign_shift(ShiftId(1), PersonId(2)), Err(InstitutionError::ShiftFull));
        assert_eq!(state.clock_in(ShiftId(1), PersonId(1), 99), Err(InstitutionError::ShiftNotActive));
        state.clock_in(ShiftId(1), PersonId(1), 100).unwrap();
        assert!(state.shift(ShiftId(1)).unwrap().clocked_in.contains(&PersonId(1)));
    }

    #[test]
    fn layoffs_reduce_funded_positions_and_raise_explicit_distress() {
        let mut state = InstitutionState::default();
        state.workforce.register_employer(employer()).unwrap();
        for person in 1..=3 {
            state.workforce.hire(EmployerId(1), PersonId(person), RoleId(10), person, 2_400).unwrap();
        }
        let (events, wellbeing) = state.cut_positions(EmployerId(1), RoleId(10), 1,
            "revenue_decline", 500, InstitutionEventId(900)).unwrap();
        assert!(matches!(events[0], WorkforceEvent::LaidOff { person: PersonId(3), .. }));
        assert_eq!(state.workforce.employer(EmployerId(1)).unwrap().roles[&RoleId(10)].funded_positions, 2);
        assert_eq!(state.workforce.employee(PersonId(3)).unwrap().status, EmploymentStatus::LaidOff);
        assert_eq!(wellbeing[0].resulting_record.stress_milli, 180);
        assert_eq!(wellbeing[0].resulting_record.exhaustion_milli, 80);
        assert_eq!(wellbeing[0].resulting_record.band, WellbeingBand::Stable);
    }

    #[test]
    fn employer_period_settlement_replays_without_repeating_layoffs_or_pressure() {
        let mut state = InstitutionState::default();
        state.workforce.register_employer(employer()).unwrap();
        for person in 1..=3 {
            state.workforce.hire(EmployerId(1), PersonId(person), RoleId(10), person, 2_400).unwrap();
        }
        state.workforce.update_financials(EmployerId(1), 20_000_000, 0).unwrap();
        let first = state.settle_employer_period(EmployerId(1), 1, 600, InstitutionEventId(3_000)).unwrap();
        state.wellbeing.apply(PressureEvent {
            id: InstitutionEventId(4_000), person: PersonId(3), source: PressureSource::FinancialShock,
            stress_delta_milli: 100, exhaustion_delta_milli: 0, tick: 601,
        }).unwrap();
        let replay = state.settle_employer_period(EmployerId(1), 1, 600, InstitutionEventId(3_000)).unwrap();
        assert_eq!(first, replay);
        assert_eq!(state.wellbeing.record(PersonId(3)).stress_milli, 280);
    }

    #[test]
    fn host_confirmed_attendance_produces_replay_safe_wage_accrual() {
        let mut state = WorkforceState::default();
        state.register_employer(employer()).unwrap();
        state.hire(EmployerId(1), PersonId(1), RoleId(10), 1, 2_400).unwrap();
        state.create_shift(WorkShift {
            id: ShiftId(4), employer: EmployerId(1), role: RoleId(10),
            starts_at: 100, ends_at: 300, capacity: 1,
            assigned: BTreeSet::new(), clocked_in: BTreeSet::new(),
        }).unwrap();
        state.assign_shift(ShiftId(4), PersonId(1)).unwrap();
        state.clock_in(ShiftId(4), PersonId(1), 120).unwrap();
        let (attendance, events) = state.record_attendance(
            InstitutionEventId(900), ShiftId(4), PersonId(1), 240, 90,
        ).unwrap();
        assert_eq!(attendance.worked_minutes, 90);
        assert_eq!(attendance.hourly_wage_minor, 250_000);
        assert!(events.iter().any(|event| matches!(event, WorkforceEvent::ClockedOut { .. })));
        assert_eq!(state.attendance(InstitutionEventId(900)), Some(&attendance));
        assert_eq!(
            state.record_attendance(InstitutionEventId(900), ShiftId(4), PersonId(1), 240, 90).unwrap().0,
            attendance,
        );
        assert_eq!(
            state.record_attendance(InstitutionEventId(900), ShiftId(4), PersonId(1), 240, 91),
            Err(InstitutionError::ConflictingEvent),
        );
    }

    #[test]
    fn closing_an_employer_records_all_layoffs_and_distress() {
        let mut state = InstitutionState::default();
        state.workforce.register_employer(employer()).unwrap();
        state.workforce.hire(EmployerId(1), PersonId(1), RoleId(10), 1, 2_400).unwrap();
        let (events, wellbeing) = state.close_employer(EmployerId(1), 50, InstitutionEventId(5_000)).unwrap();
        assert!(events.iter().any(|event| matches!(event, WorkforceEvent::EmployerClosed { .. })));
        assert_eq!(wellbeing.len(), 1);
        assert_eq!(state.workforce.employee(PersonId(1)).unwrap().status, EmploymentStatus::LaidOff);
        assert_eq!(state.workforce.employer(EmployerId(1)).unwrap().status, EmployerStatus::Closed);
    }

    #[test]
    fn revenue_shortfall_cuts_newest_hires_and_applies_wellbeing_pressure() {
        let mut state = InstitutionState::default();
        state.workforce.register_employer(employer()).unwrap();
        for person in 1..=3 {
            state.workforce.hire(EmployerId(1), PersonId(person), RoleId(10), person, 2_400).unwrap();
        }
        state.workforce.update_financials(EmployerId(1), 20_000_000, 0).unwrap();
        let (events, wellbeing) = state.settle_employer_period(
            EmployerId(1), 1, 600, InstitutionEventId(2_000),
        ).unwrap();
        assert!(events.iter().any(|event| matches!(event,
            WorkforceEvent::LaidOff { person: PersonId(3), .. })));
        assert!(events.iter().any(|event| matches!(event,
            WorkforceEvent::PeriodSettled { payroll_minor: 20_000_000, insolvent: false, .. })));
        assert_eq!(wellbeing.len(), 1);
        assert_eq!(state.workforce.employee(PersonId(3)).unwrap().status, EmploymentStatus::LaidOff);
        assert_eq!(state.workforce.employee(PersonId(1)).unwrap().status, EmploymentStatus::Active);
        assert_eq!(state.wellbeing.record(PersonId(3)).stress_milli, 180);
    }

    #[test]
    fn nafdac_inspection_can_recall_products_but_cannot_arrest() {
        let mut state = EnforcementState::default();
        state.register_agency(Agency { id: AgencyId(1), name: "NAFDAC".into(),
            kind: AgencyKind::Nafdac, jurisdiction: "Nigeria".into() }).unwrap();
        state.open_case(CaseId(1), AgencyId(1), "Unlicensed medicine distributor", 10).unwrap();
        state.record_evidence(CaseId(1), CaseEvidence { id: EvidenceId(1), source: "lab_sample_44".into(),
            description: "Laboratory result indicates contamination".into(), observed_tick: 11, strength_milli: 800 }).unwrap();
        state.record_action(CaseId(1), EnforcementAction { action_id: InstitutionEventId(1),
            kind: EnforcementActionKind::ProductRecall, tick: 12, rationale: "Documented contamination risk".into(),
            authority_reference: Some("regulatory_order_2026_01".into()) }).unwrap();
        assert_eq!(state.case(CaseId(1)).unwrap().status, CaseStatus::NoticeIssued);
        let result = state.record_action(CaseId(1), EnforcementAction { action_id: InstitutionEventId(2),
            kind: EnforcementActionKind::Arrest, tick: 13, rationale: "Attempted arrest".into(), authority_reference: None });
        assert_eq!(result, Err(InstitutionError::UnauthorizedAction));
    }

    #[test]
    fn police_arrest_and_charge_require_evidence_and_correct_order() {
        let mut state = EnforcementState::default();
        state.register_agency(Agency { id: AgencyId(2), name: "Police".into(),
            kind: AgencyKind::Police, jurisdiction: "Lagos".into() }).unwrap();
        state.open_case(CaseId(2), AgencyId(2), "Person 22", 1).unwrap();
        assert_eq!(state.record_action(CaseId(2), EnforcementAction { action_id: InstitutionEventId(19),
            kind: EnforcementActionKind::Arrest, tick: 2, rationale: "No investigation".into(), authority_reference: None }),
            Err(InstitutionError::InvalidTransition));
        state.record_action(CaseId(2), EnforcementAction { action_id: InstitutionEventId(20),
            kind: EnforcementActionKind::InvestigationStarted, tick: 2, rationale: "Report assigned for investigation".into(), authority_reference: None }).unwrap();
        assert_eq!(state.record_action(CaseId(2), EnforcementAction { action_id: InstitutionEventId(21),
            kind: EnforcementActionKind::Arrest, tick: 3, rationale: "No evidence yet".into(), authority_reference: None }),
            Err(InstitutionError::InsufficientEvidence));
        state.record_evidence(CaseId(2), CaseEvidence { id: EvidenceId(2), source: "cctv_9".into(),
            description: "Authenticated recording".into(), observed_tick: 3, strength_milli: 800 }).unwrap();
        state.record_action(CaseId(2), EnforcementAction { action_id: InstitutionEventId(22),
            kind: EnforcementActionKind::Arrest, tick: 4, rationale: "Evidence threshold met".into(), authority_reference: Some("warrant_12".into()) }).unwrap();
        state.record_action(CaseId(2), EnforcementAction { action_id: InstitutionEventId(23),
            kind: EnforcementActionKind::ChargeFiled, tick: 5, rationale: "File reviewed".into(), authority_reference: Some("charge_sheet_1".into()) }).unwrap();
        assert_eq!(state.case(CaseId(2)).unwrap().status, CaseStatus::Charged);
    }

    #[test]
    fn acute_distress_exposes_bounded_behavioral_pressures_without_diagnosis() {
        let mut state = WellbeingState::default();
        for (id, tick) in [(1, 10), (2, 11)] {
            state.apply(PressureEvent { id: InstitutionEventId(id), person: PersonId(88),
                source: PressureSource::ViolenceExposure, stress_delta_milli: 500,
                exhaustion_delta_milli: 450, tick }).unwrap();
        }
        let signal = state.behavior_signal(PersonId(88));
        assert!(signal.acute_distress);
        assert_eq!(signal.attention_disruption_milli, 935);
        assert_eq!(signal.social_withdrawal_milli, 980);
        assert_eq!(signal.work_reliability_penalty_milli, 930);
    }

    #[test]
    fn repeated_wellbeing_event_is_idempotent_and_conflicts_are_rejected() {
        let mut state = WellbeingState::default();
        let event = PressureEvent { id: InstitutionEventId(1), person: PersonId(7), source: PressureSource::JobLoss,
            stress_delta_milli: 250, exhaustion_delta_milli: 100, tick: 10 };
        let first = state.apply(event.clone()).unwrap();
        assert_eq!(state.apply(event.clone()).unwrap(), first);
        let mut conflicting = event;
        conflicting.stress_delta_milli = 300;
        assert_eq!(state.apply(conflicting), Err(InstitutionError::ConflictingEvent));
    }

    #[test]
    fn institutional_state_survives_binary_checkpoint_round_trip() {
        let mut state = InstitutionState::default();
        state.workforce.register_employer(employer()).unwrap();
        let bytes = postcard::to_allocvec(&state).unwrap();
        let restored: InstitutionState = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(restored, state);
    }
}
