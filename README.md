# Life Itself

**Life Itself** is a persistent, systemic open-world life simulation. **Simulated Reality Engine (SRE)** is its engine and technical code name. People remember, forget, talk, form reputations, experience trauma, navigate justice, make deals, and affect the lives around them. Everyday life—not just crime—is central to the simulation. NPCs must be observable as they live: following an NPC reads their real activity, presence, route, and event history rather than a scripted camera-side imitation.

## Project status

- **Python reference engine:** broad simulation and cognitive-system coverage, including population execution, social belief, memory, institutions, routines, economy, and world-event systems.
- **Portable C++20 core:** deterministic runtime, dual clocks, world persistence, spatial/sensory systems, traffic coordination, route planning, campaign continuity, evidence provenance, and decision history.
- **Web application:** React, TypeScript, and Vite foundation with simulation-facing contracts and an API adapter boundary.
- **Unreal Engine:** presentation, animation, physics, assets, and runtime integration are not yet implemented.
- **Playable vertical slice:** the simulation systems are not yet connected into a finished player-facing crime-to-investigation loop. The browser app is a foundation, not yet an authoritative live simulation client.

See [the production implementation status](docs/PRODUCTION-IMPLEMENTATION-STATUS.md) for the current boundary between implemented systems and remaining work.

## Architecture

The simulation domain remains engine-independent. Python is the broad reference implementation; C++20 provides a portable native core. Hosts submit validated commands and consume immutable state snapshots. Unreal and browser presentation layers must not own or invent authoritative simulation state.

```mermaid
flowchart TD
    A[World inputs and scheduled ticks] --> B[Deterministic simulation core]
    B --> C[Social memory and belief]
    B --> D[Population routines and economy]
    B --> E[Travel presence and encounters]
    B --> F[Traffic and spatial systems]
    B --> G[Institutions justice and campaign]
    C --> H[Persistent world state]
    D --> H
    E --> H
    F --> H
    G --> H
    H --> I[Versioned snapshots and replay]
    I --> J[Presentation adapters]
    J --> K[Browser application]
    J --> L[Future Unreal integration]
```

## Getting started

### Python reference engine

Requirements: Python 3.10+.

```bash
python -m pip install pytest
python -m pytest -q
```

### Portable C++ core

Requirements: C++20 and CMake 3.20+.

```bash
cmake -S cpp -B build
cmake --build build
ctest --test-dir build --output-on-failure
```

### Browser application

Requirements: Node.js 22+ and npm.

```bash
npm install
npm run dev
```

Create and preview a production build:

```bash
npm run build
npm run preview
```

The browser contracts are defined in `src/types/domain-contracts.ts`. The API adapter uses `VITE_SIMULATION_API_URL`; endpoint and streaming behavior are documented in [the simulation HTTP API guide](docs/SIMULATION-HTTP-API.md). The UI does not become authoritative until connected to a running simulation API.

## Key systems

- **Atomic world ticks:** travel, physical presence, confirmed encounters, and social processing execute in an ordered transaction with rollback and replay protection. See [the world tick pipeline](docs/WORLD-TICK-PIPELINE.md).
- **Commerce and living markets:** businesses publish inventory-backed goods, concrete purchases settle through the shared double-entry ledger, and scarcity pricing responds deterministically to fulfilled demand and explicit restocking. Households share ledger wallets with dependant membership and category budget envelopes; attendance-backed wages credit the shared household wallet, household purchases stage the ledger, shop stock and budget receipt together, and due bills can be settled from the shared wallet. A read-only hardship assessment compares real wallet funds, due/overdue bills, household size and an explicit reserve policy. Suppliers, paid supply orders, physical deliveries, production recipes with ledger-backed operating costs, stock-shortage queries and explicit business closures are represented in the enterprise network. Business cash-flow entries are reconciled to the real treasury movement in each referenced ledger transaction. Production-backed sales, supplier payments, production costs and attendance-backed payroll are classified automatically; capital injections and owner withdrawals can be explicitly classified. Financial-period settlement now uses those actual cash flows and treasury overdrafts to determine reserves, payroll affordability and insolvency, falling back to configured period values only when no cash-flow entries exist for that period. Deterministic replenishment planning ranks viable supplier quotes against real shortages, in-transit orders, stock, currency and treasury affordability; an explicit stock signal can execute and journal the selected order without introducing scheduled procurement jobs. Persisted per-good reorder floors and target stock levels can drive that decision from explicit stock signals. A production site can replenish a registered shop listing from its actual stock through an atomic journalled tick, with shop revenue routed back to the production treasury and payroll required to draw from that same treasury; closing a linked production business closes its employer, lays off active employees, removes shift assignments and records job-loss wellbeing consequences in the same tick. Explicit financial-period settlement now propagates employer insolvency into production-site closure and remaining layoffs atomically, with a journalled settlement record. Need-driven NPC shopping now selects and persists an exact affordable shop/good, reserves and approaches that shop, waits for host-authoritative presence and inspection, then atomically settles the sale, decrements stock and delivers inventory. Household purchases enforce shared-wallet category budgets. Consumption remains a separate catalog-declared action: item-specific ConsumptionEffect bindings require the exact inventory debit before applying negative need-pressure deltas, so purchasing alone never satisfies a need. See [economic life systems](docs/ECONOMIC-LIFE-SYSTEMS.md) and [institutions, workforce and enforcement](docs/INSTITUTIONS-WORKFORCE-AND-ENFORCEMENT.md#inventory-backed-commerce).
- **Institutions and workforce:** employers maintain funded positions, revenue, reserves and payroll; period settlement can trigger deterministic layoffs, shift assignments and attendance are capacity- and time-validated, and job loss feeds inspectable wellbeing pressure. Host-confirmed worked minutes now produce replay-safe attendance records and per-employee wage transfers to registered wallets inside an atomic simulation tick; projected payroll affordability remains a separate employer viability calculation. Police and NAFDAC have distinct evidence-backed enforcement powers. See [institutions, workforce and enforcement](docs/INSTITUTIONS-WORKFORCE-AND-ENFORCEMENT.md) and [economic life systems](docs/ECONOMIC-LIFE-SYSTEMS.md).
- **Population execution:** deterministic LOD scheduling, subsystem budgets, checkpoint participants, rollback, goal-driven actions, concrete inventory effects, exclusive world-object reservations, exact-target reservation for planner-selected resources, and inspectable NPC interactions. Follow snapshots expose the same object discovery, approach, progress, and completion evidence used by simulation state. Purpose-checked travel prevents arbitrary vehicle journeys. See [live NPC simulation and following](docs/architecture/LIVE-NPC-SIMULATION-AND-FOLLOWING.md) and the [population execution loop](docs/POPULATION-EXECUTION-LOOP.md).
- **Spatial and traffic simulation:** deterministic spatial indexing, perception, lane capacity, intersection conflict zones, collision avoidance, route planning, lease renewal, and occupancy-preserving deadlock proposals. The new Rust streaming foundation adds bounded city-tile residency, generation-checked asynchronous loads, explicit residency pins, and persistent entity placement that survives visual tile unloads. See [spatial streaming](docs/SPATIAL-STREAMING.md) and [durable traffic recovery](docs/DURABLE-TRAFFIC-RECOVERY.md).
- **Information provenance:** claims retain source lineage through NPC-to-NPC relays; repeated retellings do not become independent evidence. Belief revisions and moral decision records retain their evidence context. See [information provenance](docs/INFORMATION-PROVENANCE.md).
- **Campaign continuity:** immutable archived timelines, ghost influence, and cross-life campaign knowledge. See [campaign life continuity](docs/CROSS-LIFE-CAMPAIGN-KNOWLEDGE.md).

## Visualizer and product naming

- **GitHub Pages visualizer:** [michaelkage.github.io/Life-Itself](https://michaelkage.github.io/Life-Itself/)
- **Game/product:** Life Itself
- **Engine/code name:** Simulated Reality Engine (SRE)
- **Python package and C++ namespace:** `simreality`
- **Repository:** [michaelkage/Life-Itself](https://github.com/michaelkage/Life-Itself)

## External architecture references

- [Openworld Engine](https://github.com/jwhengeveld/openworld-engine): reviewed as a reference for city/game/engine separation, real-world city data, streamed spatial tiles, capability-oriented game modules and verified content packages. It is not an SRE dependency. Its README states a non-commercial restriction and separate third-party asset licences; do not reuse code or assets without checking the exact applicable permissions. See [the evaluation record](docs/EXTERNAL-ENGINE-REFERENCE.md).

## Contributing and implementation history

Use the focused architecture guides under `docs/` for subsystem contracts and invariants. Historical implementation notes and the former running README changelog are preserved in [CHANGELOG.md](CHANGELOG.md). The remote branch and pull-request disposition is documented in the [branch consolidation audit](docs/BRANCH-CONSOLIDATION-AUDIT.md).
