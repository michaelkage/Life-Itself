# External Engine Reference: Openworld Engine

Reviewed: 2026-12-30

## Repository

- Project: [jwhengeveld/openworld-engine](https://github.com/jwhengeveld/openworld-engine)
- Project site: https://jwhengeveld.github.io/openworld-engine/
- Default branch: `main`
- Repository description: browser open-world engine set in a real city at full scale, using Three.js, WebGPU and open map data.
- Primary implementation language reported by GitHub: JavaScript.
- Repository access: public, read-only for this SRE workspace connection.

This is an external architecture reference, not an SRE dependency or a source of copied implementation. Revisit the repository and its documentation before adopting any design.

## Relevant architecture ideas to evaluate for SRE

1. **Engine / city / game separation.** The project describes a downward-only dependency model: city data, game modules and engine capabilities are separate. Evaluate a similar boundary for SRE between authoritative simulation, city/world content, and presentation/gameplay modules.
2. **Real-world city data.** It demonstrates city packages built from open map and municipal datasets. Evaluate an import pipeline for roads, buildings, addresses, land use, shops and transit while preserving source provenance, data dates and per-dataset licensing.
3. **Streaming spatial tiles and level of detail.** Its README describes 250-metre tiles, background construction and simplified distant representations. Evaluate this for SRE world streaming, while keeping NPC decisions and authoritative state deterministic and independent of renderer LOD.
4. **Host-independent game modules.** Its game folders expose a small lifecycle contract and request city capabilities. Evaluate capability-oriented SRE modules with explicit event/state contracts rather than direct cross-module mutation.
5. **Extensible content packages.** It documents package manifests with file sizes and SHA-256 checksums, offline local caching and version-based updates. Evaluate signed/verified content manifests and compatibility checks for SRE world packs.
6. **Multi-modal movement and public transport.** Walking, cycling, driving, sailing, swimming, flying, traffic and transit are represented in one world. Compare its presentation/traffic concerns with SRE's stricter rule that NPC vehicle use must be goal-driven and host movement/presence remains authoritative.

## Licensing and reuse warning

The repository README states that the project licence is based on MIT terms **but excludes commercial use**, and also lists third-party assets and code with separate licences and exceptions. Do not copy, vendor, adapt, or redistribute its code/assets into SRE unless the exact applicable licence and permissions are reviewed and permit the intended use. Earlier versions may have different terms; verify the exact revision and each asset's provenance before reuse.

## SRE evaluation status

- [x] Repository URL and project identity recorded.
- [x] README architecture and licensing statements reviewed.
- [ ] Inspect source modules and data formats in depth.
- [ ] Compare world streaming, tile construction, map ingestion and traffic adapters with SRE's Rust contracts.
- [ ] Record only independently useful design decisions; do not import implementation without licence clearance.

