# Institutions, Workforce, Enforcement and Wellbeing

The Rust simulation now has authoritative institutional state alongside world,
population and economy state. The sre-institutions crate is engine-independent
and serializable; SimulationState persists it and SimulationEvent::Institution
provides the journal envelope for explicit transitions.

## Inventory-backed commerce

The economy now owns a serializable commerce market alongside its shared ledger.
A listing identifies its seller, seller treasury account, good, currency, base
price, available stock and bounded price elasticity. A purchase is a concrete
buyer command: it validates stock and account currencies, posts the balanced
ledger transaction, decrements inventory, updates demand pressure and stores a
sale receipt as one staged state transition. `SimulationRuntime::execute_commerce_purchase`
places that operation inside the whole-tick transaction and journals the exact
ledger postings alongside the receipt. A rejected purchase publishes neither.

A transaction ID can be replayed with the same purchase request and returns the
original receipt without charging the buyer or consuming stock twice. Reusing
that ID for different purchase details is rejected. Failed or underfunded
settlements leave both the ledger and inventory unchanged.

Prices are deterministic. The scarcity premium is calculated from fulfilled
demand relative to remaining stock and a listing's configured maximum
elasticity. Explicit restocking increases supply and reduces that pressure.
`SimulationRuntime::execute_commerce_restock` journals deliveries/restocks as
atomic events too, with event-ID replay protection. Customer wallets are registered against ledger accounts, and shopfronts bind
a physical service-point object and location to the listings actually sold there.
`SimulationRuntime::execute_npc_shop_purchase` resolves the NPC's wallet
from that registration and rejects purchases unless the NPC's authoritative
presence is at the shop and its object ledger contains a completed inspection
of that exact service point. The purchase and receipt are then committed to the
simulation journal as one atomic tick. `Economy::plan_customer_shopping` now
provides a read-only deterministic quote from an explicit need profile: it
filters registered shopfronts to acceptable goods, checks live stock, wallet
currency and affordability, then chooses the lowest unit price with stable
shopfront/listing tie-breaks. It may quote an affordable partial quantity and
does not reserve stock or mutate money. The caller must still connect the quote to goal creation and purposeful travel. After physical inspection, `execute_npc_shop_purchase_and_deliver` commits the sale and purchased quantity into NPC inventory in one tick; `execute_npc_household_shop_purchase_and_deliver` additionally checks the household shared wallet and category budget. Both expose separate sale and inventory-delivery journal events. A separate consumption action with declared need effects is still required; purchasing never satisfies a need by itself.

The engine does not invent buyers, sales, production, deliveries or market
shocks; those enter through observed or explicitly simulated events. Production,
supplier networks and the full autonomous household shopping lifecycle remain
future integrations.

## Workforce and employers

- Employers own departments/roles, funded positions, current headcount, cash
  reserves, per-period revenue and operating costs.
- Hiring is rejected when a role has no funded position or the employer is not
  operating.
- Shifts are explicit simulation-time intervals with capacity, role matching,
  assignment and clock-in/clock-out state. `WorkforceState::record_attendance`
  requires a currently clocked-in employee and host-confirmed worked minutes,
  then records a replay-safe attendance event. The system never teleports an NPC
  to work or dispatches a scheduled NPC job.
- Period settlement compares revenue plus reserves against operating costs and
  payroll. If the employer cannot afford its workforce, it cuts funded positions
  deterministically, selecting the highest payroll savings and then the newest
  hire within that role. A remaining cash shortfall marks the employer insolvent.
- A closure can terminate the employer's operation and records layoffs for its
  active workforce. Reopening/hiring requires a new explicit state transition.

Amounts are integer minor currency units. Projected payroll affordability is calculated from hourly wage and contracted minutes, avoiding floating-point drift. Separately, `Economy::settle_attendance_wage` pays the employee's registered ledger wallet from the employer account using the exact worked minutes in a confirmed attendance record. `SimulationRuntime::execute_work_shift_clock_out_and_pay` commits clock-out, attendance, wage transfer and payroll receipt in one atomic journaled tick. Attendance IDs prevent duplicate pay and failed settlement rolls back the clock-out. Period viability settlement is monotonic, replay-stable and staged before publication. Repeating a committed period returns the original settlement and layoff outcomes instead of charging payroll or stress twice. Funded positions can be increased explicitly when an employer recovers.

## Public agencies and due-process enforcement

Agencies are typed by mandate: Police, NAFDAC, Environmental Protection, Fire
Service, Traffic Authority, Public Health and Labour Inspectorate.

Cases have a subject, evidence records, status and action history. Evidence
retains source, description, observation tick and a bounded strength value.
Action authorization is checked against the agency mandate:

- Police can investigate, stop/question, arrest and file charges.
- NAFDAC and other relevant regulators can inspect, collect samples, issue
  compliance notices, recall products, seize goods and suspend facilities.
- Arrest and charge transitions require recorded evidence; charges require an
  arrest transition first.
- Regulatory corrective actions require evidence. A regulator cannot perform a
  police arrest through the same case API.

This is a simulation rule model, not a claim to encode every Nigerian statute or
court procedure. Jurisdiction, agency identity, evidence and authority
references are explicit data so jurisdiction-specific policy can be expanded
without hiding legal decisions in generic AI behaviour.

## Wellbeing and social consequences

Wellbeing records track bounded stress and exhaustion signals. They are not
medical diagnoses. Explicit stressors include job loss, shift overload, unsafe
work, financial shock, violence exposure, bereavement and explicit support/rest.
The derived bands are Stable, Strained, Burnout Risk and Acute Distress.

Financially triggered layoffs automatically create replay-safe job-loss pressure
events. The authoritative NPC-follow observation combines the real activity
snapshot with stress, exhaustion, attention-disruption, social-withdrawal and
work-reliability signals. Downstream goal and social planners can consume these
bounded signals; the follow camera itself does not invent reactions. Support and
recovery are explicit events; there is no invisible daily stress decay, random
mental breakdown, or automatic recovery. Acute distress is not a psychiatric
diagnosis and does not force a person into a single scripted behaviour.

## Event and persistence contract

InstitutionState is part of the simulation checkpoint. InstitutionEvent
contains workforce, enforcement and wellbeing outcomes for the simulation
journal. Event IDs are stable caller-supplied identities; duplicate content is
idempotent where a subsystem accepts replay, and conflicting reuse is rejected.
Cross-subsystem changes should be staged in SimulationRuntime::execute_tick
so a failed late phase cannot publish a partial layoff or enforcement result.

## Current boundary

The Rust foundation now models employers, headcount, shifts, explicit layoffs,
revenue/payroll pressure, regulator mandates, evidence-backed case actions and
wellbeing consequences. It does not yet automatically create businesses from
street-level world activity, generate reports from observed NPC actions, route
NPCs into work through physical movement, or provide a full courts/healthcare/
social-benefits simulation. Those require explicit adapters and domain events;
they must not be simulated by fabricated background jobs.
