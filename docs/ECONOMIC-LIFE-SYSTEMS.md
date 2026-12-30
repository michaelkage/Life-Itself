# Economic Life Systems

This guide records the current Rust contracts and the remaining integration boundary for household purchasing, business supply chains and employment.

## Shared household finance

The economy now owns a serializable `HouseholdRegistry`. A household has one authoritative ledger wallet, explicit members, dependant flags, category budget envelopes, a monotonic budget period and replay-safe spending receipts.

Registering a household maps its members to the same wallet identity for commerce. It does not mint or duplicate balances. `Economy::purchase_for_household` stages the market purchase and category-budget update together: the purchase must use a registered household member, a shopfront that actually lists the good, and an active budget envelope with enough remaining allowance. The ledger, stock decrement and budget receipt commit together. Duplicate transaction IDs cannot charge or consume stock twice.

Budgets are explicit policy, not simulated needs. The host advances a household's budget period deliberately; dependants do not receive independent wallets by default. A missing budget is not unlimited spending.

## Suppliers, production and deliveries

The economy now owns an `EnterpriseNetwork` containing suppliers, production sites, recipes, supply orders, delivery receipts, production receipts and closures.

- Suppliers hold explicit quantities by `GoodId` and a settlement account.
- Production sites have a treasury account, inventory, operating status and a per-batch capacity.
- A supply order checks supplier and site status, verifies available stock, settles payment through the shared double-entry ledger, and reserves supplier stock. It does not deliver stock automatically.
- A separate delivery event transfers reserved stock to the site. Delivery IDs are replay-safe.
- A production event checks recipe enablement, site status, capacity and every required input before consuming inputs and creating outputs. Production event IDs are replay-safe.
- `shortage_for` exposes the exact shortfall for a site/good pair.
- Finished stock can be moved from a production site into an explicitly registered shopfront listing through `restock_shopfront_from_site`; the commerce restock receipt prevents duplicate public stock.
- A production site can be explicitly closed with a tick and reason. Closed sites cannot order/deliver/produce through the operating-only paths.

All stock changes are concrete and inspectable. No supplier deliveries, production batches, customer sales or business closures are generated in the background.

## Workforce and wages

The institutions crate already models employers, roles, funded positions, hiring, explicit shifts, role/capacity validation, clock-in/out, period payroll requirements, deterministic layoffs, employer insolvency and closure. Job loss can feed the wellbeing stressor system.

The current workforce period settlement calculates payroll affordability from contracted weekly minutes and hourly wage, then reduces funded positions if revenue and reserves cannot cover operating costs and payroll. This is a business viability/layoff decision; it is not yet a per-employee ledger wage disbursement based on host-confirmed attended minutes. Do not interpret the projected payroll number as wages already paid.

The next integration must use host-confirmed attendance duration, map each employee to a ledger wallet, pay only accrued unpaid wages, retain a replay-safe pay statement, and stage employer reserve, employee balances, attendance accrual and wellbeing consequences in one simulation tick. It must not infer attendance from a schedule or teleport employees to shifts.

## Autonomous shopping: remaining end-to-end work

The existing commerce quote is read-only and exact-target object reservation is available. The household API now adds shared wallet and budget constraints. The enterprise network can replenish real shop stock. These foundations are deliberately separate so the simulation composition root can stage them atomically.

The complete autonomous lifecycle is not yet wired into the Rust NPC goal loop. The remaining work is:

1. Bind explicit need categories to acceptable `GoodId` sets and desired quantities; never infer that a particular product satisfies a need.
2. When a configured measured need crosses its threshold, create or retain a shopping goal and persist the selected quote against that goal.
3. Reserve and approach the exact selected shop object; keep physical arrival and inspection host-authoritative.
4. After inspection, execute the purchase in the whole-tick transaction using the household budget/wallet where applicable.
5. Deliver the purchased quantity to the NPC's inventory with an idempotent receipt.
6. Expose the purchase and delivery in the follow snapshot.
7. Consume goods only through a separate declared action effect. A purchase alone must never reduce a need value.

## Cross-system invariants

- The shared ledger remains the only source of money balances.
- Every money movement uses balanced integer-minor-unit postings.
- Every inventory change names its source event and has a replay identity.
- Stock cannot appear at a shop merely because a buyer wants it.
- Production consumes inputs before outputs exist.
- Budget envelopes constrain household purchases but do not create funds.
- Employment, shifts and travel remain explicit world actions; no scheduled job dispatch is introduced.
- A failed late stage must roll back all earlier money, inventory, household, workforce and world changes when composed through the simulation atomic-tick coordinator.
