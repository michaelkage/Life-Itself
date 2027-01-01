# Economic Life Systems

This guide records the current Rust contracts and the remaining integration boundary for household purchasing, business supply chains and employment.

## Shared household finance

The economy now owns a serializable `HouseholdRegistry`. A household has one authoritative ledger wallet, explicit members, dependant flags, category budget envelopes, a monotonic budget period and replay-safe spending receipts.

Registering a household maps its members to the same wallet identity for commerce and, unless a conflicting employee wallet was already registered, for payroll credits. Attendance-backed wages therefore enter the shared household ledger wallet and become available to household budgets without minting or duplicating balances. `Economy::purchase_for_household` stages the market purchase and category-budget update together: the purchase must use a registered household member, a shopfront that actually lists the good, and an active budget envelope with enough remaining allowance. The ledger, stock decrement and budget receipt commit together. Duplicate transaction IDs cannot charge or consume stock twice.

Budgets are explicit policy, not simulated needs. The host advances a household's budget period deliberately; dependants do not receive independent wallets by default. A missing budget is not unlimited spending. `PopulationState::assess_household_finances` evaluates actual shared-wallet funds against due and overdue obligations, household size and a caller-configured per-member reserve. It exposes Stable, Strained or Critical hardship without inventing income, charging bills or silently changing NPC needs.

## Suppliers, production and deliveries

The economy now owns an `EnterpriseNetwork` containing suppliers, production sites, recipes, supply orders, delivery receipts, production receipts and closures.

- Suppliers hold explicit quantities by `GoodId` and a settlement account.
- Production sites have a treasury account, inventory, operating status and a per-batch capacity.
- A supply order checks supplier and site status, verifies available stock, settles payment through the shared double-entry ledger, and reserves supplier stock. It does not deliver stock automatically. SimulationRuntime::execute_enterprise_supply_order journals the paid reservation.
- A separate delivery event transfers reserved stock to the site. Delivery IDs are replay-safe. SimulationRuntime::execute_enterprise_supply_delivery journals the physical receipt.
- A production event checks recipe enablement, site status, capacity and every required input before consuming inputs and creating outputs. Production event IDs are replay-safe. SimulationRuntime::execute_enterprise_production journals the input/output transformation and operating-cost transaction.
- `shortage_for` exposes the exact shortfall for a site/good pair.
- `plan_replenishment` evaluates supplied live supplier quotes against the target stock level, current supplier inventory, currency compatibility, available non-overdraft treasury funds, and undelivered orders already in transit. It chooses the lowest viable unit price, then shortest lead time, then stable supplier ID. The quote is read-only and can return a partial order when supplier stock or cash cannot cover the full deficit. `SimulationRuntime::execute_enterprise_replenishment` executes and journals that decision only when called with an explicit stock signal; it does not poll on a timer or fabricate deliveries. Persisted `InventoryReorderPolicy` records add a per-site/per-good reorder floor and target. `execute_enterprise_reorder_signal` evaluates the policy against on-hand plus in-transit stock and invokes procurement only below the floor; disabled policies do nothing. Policies are evaluated on explicit business/stock signals, not scheduled jobs.
- Finished stock can be moved from a production site into an explicitly registered shopfront listing through `restock_shopfront_from_site`; the commerce restock receipt prevents duplicate public stock.
- A production site can be explicitly closed with a tick and reason. Closed sites cannot order/deliver/produce through the operating-only paths. SimulationState stores a unique explicit production-site-to-employer binding and requires the employer payroll account to be that site's treasury. SimulationRuntime::execute_business_closure validates that binding, then closes the site and employer in the same atomic tick, lays off all active employees, removes their shift assignments, and applies the configured job-loss wellbeing events. Consequently, shop revenue, production costs, supplier payments and wages all use the same business treasury; employee wage credits flow into their registered household shared wallets. `SimulationRuntime::execute_business_financial_settlement` now settles an explicit employer period against revenue, reserves, operating costs and payroll. If the employer becomes insolvent, it closes the linked production site and employer in that same atomic tick, lays off any remaining staff, removes shifts and records all job-loss wellbeing consequences in one financial-settlement event.

Production runs now calculate operating cost from actual output quantity and the site's configured per-unit cost, then debit the site treasury and credit its designated operating-cost account in the same staged ledger/inventory transaction. A production run requires its own transaction ID and replay identity. Insolvency propagation is performed only when a caller explicitly settles a business period; there is no scheduled financial polling or automatic background closure.

Business cash-flow reconciliation is now available through `BusinessCashFlowBook`. A classified entry must reference an existing ledger transaction, the site's actual treasury account and a real signed treasury movement; the category is rejected if its inflow/outflow direction disagrees with the postings. Period statements aggregate sales, supplier payments, production costs, payroll, capital injections and owner withdrawals, and reconcile opening cash + net movement = closing treasury balance. The simulation composition root automatically classifies production-backed shop sales, supplier payments, production operating-cost debits and attendance-backed payroll in the same atomic tick that commits the underlying ledger transaction. Capital injections and owner withdrawals use the same explicit classification API because they have no dedicated gameplay command yet. Non-production merchants remain outside a production site's cash-flow book. `execute_business_financial_settlement` now reconciles the employer's opening reserve, sales inflow, actual supplier/production/payroll outflows and any opening treasury overdraft from the cash-flow statement before calculating payroll affordability and insolvency. If a period has no classified cash-flow entries, the explicitly configured employer period values remain the fallback; the reserve is still reconciled to the actual treasury balance.

All stock changes are concrete and inspectable. No supplier deliveries, production batches, customer sales or business closures are generated in the background.

## Workforce and wages

The institutions crate already models employers, roles, funded positions, hiring, explicit shifts, role/capacity validation, clock-in/out, period payroll requirements, deterministic layoffs, employer insolvency and closure. Job loss can feed the wellbeing stressor system.

Workforce period settlement calculates payroll affordability from contracted weekly minutes and hourly wage, then reduces funded positions if revenue and reserves cannot cover operating costs and payroll. If the remaining operating costs still exceed available funds, the simulation composition root closes the bound production site and employer atomically. This remains distinct from actual wage disbursement.

Actual wages now have a separate attendance-backed path. `WorkforceState::record_attendance` requires an employee who is assigned and clocked in, accepts host-confirmed worked minutes, clocks the employee out, and stores a replay-safe attendance record containing the role's hourly wage. `Economy::settle_attendance_wage` resolves the employer's registered treasury account and transfers the calculated amount to the registered employee wallet, keyed by the attendance event ID. Employee wallets may point at a household's shared wallet so wages become household income without duplicating balances. `SimulationRuntime::execute_work_shift_clock_out_and_pay` stages clock-out, attendance, wage ledger postings and the payroll receipt in one atomic journaled tick. Replayed attendance cannot pay twice; insufficient employer funds roll back the clock-out and all ledger changes. It never infers worked minutes from the shift schedule or teleports employees to work.

## Autonomous shopping: remaining end-to-end work

The existing commerce quote is read-only and exact-target object reservation is available. Quotes for household members now cap the affordable quantity against the active category budget before selecting a shop; a missing or exhausted category budget yields no purchasable quote, matching settlement policy. The household API also adds shared wallet and budget constraints. The enterprise network can replenish real shop stock. These foundations are deliberately separate so the simulation composition root can stage them atomically. The production-to-shop transfer and production-site/employer closure paths now have explicit atomic, journalled runtime entry points.

The Rust population decision loop now connects configured need goals to explicit shopping profiles. When measured need pressure crosses its configured threshold, it selects the cheapest currently affordable shopfront for an explicitly acceptable good, persists the exact quote against the goal, reserves that exact ServicePoint and approaches it. After the host reports physical arrival, the NPC completes inspection; only then does the same atomic population tick settle the sale, apply household budget limits where registered, deliver inventory, clear the shopping intent and complete the shopping goal. A durable transaction allocator and replay receipts prevent duplicate purchase/delivery. The remaining lifecycle requirement is to configure the separate consumption action for each relevant good:

1. Bind each shopping goal category to an explicit `CommerceNeedProfile` listing acceptable `GoodId` values and desired quantity. The simulation never guesses which product satisfies a need.
2. Configure a distinct consumption action with `InventoryEffectKind::Consume` for the exact good/quantity and a separate `NeedEffect` for the need it satisfies. Its precondition can use the automatically maintained `inventory/{good_id}/available` fact.
3. The need-driven planner selects and persists one exact shop quote, reserves the exact shop object and approaches it. Physical arrival and inspection remain host-authoritative.
4. On completed inspection, the whole-tick transaction settles the purchase, decrements shop stock, records the sale and delivers the purchased quantity to NPC inventory. Household members additionally require an available category budget.
5. The follow observation exposes the selected quote before purchase and the resulting inventory/action/need state after purchase and consumption.
6. The consumption action alone removes goods and applies its item-specific negative NeedEffects, after the inventory debit succeeds. A purchase alone never satisfies a need; the consumption action must have a matching inventory debit and a negative configured need-pressure delta. Generic action need effects remain explicit for non-consumption actions.

## Cross-system invariants

- The shared ledger remains the only source of money balances.
- Every money movement uses balanced integer-minor-unit postings.
- Every inventory change names its source event and has a replay identity.
- Stock cannot appear at a shop merely because a buyer wants it.
- Production consumes inputs before outputs exist.
- Budget envelopes constrain household purchases but do not create funds.
- Employment, shifts and travel remain explicit world actions; no scheduled job dispatch is introduced.
- A failed late stage must roll back all earlier money, inventory, household, workforce and world changes when composed through the simulation atomic-tick coordinator.
