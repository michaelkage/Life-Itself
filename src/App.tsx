import { useCallback, useEffect, useMemo, useState } from 'react';
import type {
  DistrictSummary,
  SimulationCommand,
  SimulationRuntimePort,
  WorldEventSummary,
  WorldSnapshot,
} from './types/domain-contracts';
import { createConfiguredSimulationRuntime } from './lib/simulation-runtime';

type PageId = 'overview' | 'districts' | 'society' | 'economy' | 'history' | 'campaigns';
type SimulationCommandInput = SimulationCommand extends infer Command
  ? Command extends { readonly commandId: string } ? Omit<Command, 'commandId'> : never
  : never;

const navigation: ReadonlyArray<{ id: PageId; label: string; icon: string }> = [
  { id: 'overview', label: 'Overview', icon: '◈' },
  { id: 'districts', label: 'Districts', icon: '▦' },
  { id: 'society', label: 'Society', icon: '◎' },
  { id: 'economy', label: 'Economy', icon: '◇' },
  { id: 'history', label: 'History', icon: '◷' },
  { id: 'campaigns', label: 'Campaigns', icon: '⌂' },
];

const pageCopy: Record<PageId, { eyebrow: string; title: string; description: string }> = {
  overview: {
    eyebrow: 'World control center',
    title: 'A world of its own.',
    description: 'A persistent life simulation shaped by people, relationships, institutions and time.',
  },
  districts: {
    eyebrow: 'World systems / geography',
    title: 'Districts',
    description: 'Inspect the districts represented in the latest authoritative world snapshot.',
  },
  society: {
    eyebrow: 'World systems / people',
    title: 'Society',
    description: 'Population and social-system summaries exposed by the connected simulation service.',
  },
  economy: {
    eyebrow: 'World systems / resources',
    title: 'Economy',
    description: 'Economic telemetry will appear here when the simulation API exposes its domain projection.',
  },
  history: {
    eyebrow: 'World systems / events',
    title: 'World history',
    description: 'Recent authoritative events, ordered by simulation tick.',
  },
  campaigns: {
    eyebrow: 'World systems / persistence',
    title: 'Campaign',
    description: 'The currently connected campaign identity and its live simulation revision.',
  },
};

function formatClock(snapshot: WorldSnapshot): string {
  const hour = Math.floor(snapshot.clock.minuteOfDay / 60);
  const minute = snapshot.clock.minuteOfDay % 60;
  return `Day ${snapshot.clock.day} · ${String(hour).padStart(2, '0')}:${String(minute).padStart(2, '0')}`;
}

function formatTick(tick: number): string {
  return new Intl.NumberFormat().format(tick);
}

function statusLabel(connection: string): string {
  switch (connection) {
    case 'connected': return 'Connected';
    case 'connecting': return 'Connecting';
    case 'disconnected': return 'Disconnected';
    default: return 'Not configured';
  }
}

function StatusDot({ state }: { state: 'good' | 'warn' | 'bad' }) {
  return <span aria-hidden="true" className={`status-dot status-${state}`} />;
}

function MetricCard({ label, value, detail }: { label: string; value: string; detail: string }) {
  return (
    <article className="stat-card">
      <div className="stat-label">{label}</div>
      <div className="stat-value">{value}</div>
      <div className="stat-foot">{detail}</div>
    </article>
  );
}

function EventList({ events }: { events: readonly WorldEventSummary[] }) {
  if (events.length === 0) {
    return <div className="empty-state"><span>◷</span><strong>No recent events</strong><p>The connected runtime has not published any recent world events.</p></div>;
  }
  return (
    <ol className="event-list">
      {events.map((event) => (
        <li className="event-row" key={event.id}>
          <div className="event-marker" />
          <div className="event-copy">
            <div className="event-meta"><span>{event.category}</span><time>Tick {formatTick(event.tick)}</time></div>
            <strong>{event.title}</strong>
            <p>{event.description}</p>
            {event.involvedEntityIds.length > 0 && (
              <small>{event.involvedEntityIds.length} involved {event.involvedEntityIds.length === 1 ? 'entity' : 'entities'}</small>
            )}
          </div>
        </li>
      ))}
    </ol>
  );
}

function DistrictList({ districts, onInspect, busy }: {
  districts: readonly DistrictSummary[];
  onInspect: (district: DistrictSummary) => void;
  busy: boolean;
}) {
  if (districts.length === 0) {
    return <div className="empty-state"><span>▦</span><strong>No district projection available</strong><p>The API is connected, but this snapshot contains no district records.</p></div>;
  }
  return (
    <div className="district-list">
      {districts.map((district) => (
        <article className="district-row" key={district.id}>
          <div className="district-main">
            <div className="district-name">{district.name}</div>
            <div className="district-meta">
              <span>{formatTick(district.population)} residents</span>
              <span className={`condition condition-${district.activity}`}>{district.activity.replace(/_/g, ' ')}</span>
            </div>
          </div>
          <div className="district-condition">
            <div className="condition-track"><span style={{ width: `${Math.round(Math.max(0, Math.min(1, district.condition)) * 100)}%` }} /></div>
            <small>Condition {Math.round(district.condition * 100)}%</small>
          </div>
          <button className="quiet-button" disabled={busy} onClick={() => onInspect(district)}>Inspect</button>
        </article>
      ))}
    </div>
  );
}

export function App() {
  const [activePage, setActivePage] = useState<PageId>('overview');
  const [connection, setConnection] = useState<'unconfigured' | 'connecting' | 'connected' | 'disconnected'>('unconfigured');
  const [snapshot, setSnapshot] = useState<WorldSnapshot | null>(null);
  const [runtime, setRuntime] = useState<SimulationRuntimePort | null>(null);
  const [commandBusy, setCommandBusy] = useState(false);
  const [commandMessage, setCommandMessage] = useState<string | null>(null);
  const [commandError, setCommandError] = useState<string | null>(null);
  const [lastUpdated, setLastUpdated] = useState<string | null>(null);

  useEffect(() => {
    const configuredRuntime = createConfiguredSimulationRuntime();
    if (!configuredRuntime) {
      setConnection('unconfigured');
      return;
    }

    let mounted = true;
    setRuntime(configuredRuntime);
    setConnection('connecting');

    const applySnapshot = (next: WorldSnapshot) => {
      setSnapshot((current) => current && next.revision < current.revision ? current : next);
      setLastUpdated(new Date().toISOString());
      setConnection('connected');
    };

    const controller = new AbortController();
    void configuredRuntime.getWorldSnapshot(controller.signal).then((result) => {
      if (!mounted) return;
      if (result.ok) {
        applySnapshot(result.value);
        setCommandError(null);
      } else if (result.error.code !== 'ABORTED') {
        setConnection('disconnected');
        setCommandError(result.error.message);
      }
    });

    const unsubscribe = configuredRuntime.subscribe(
      (next) => { if (mounted) applySnapshot(next); },
      (error) => {
        if (mounted) {
          setConnection('disconnected');
          setCommandError(error.message);
        }
      },
    );

    return () => {
      mounted = false;
      controller.abort();
      unsubscribe();
    };
  }, []);

  const page = pageCopy[activePage];
  const recentEvents = useMemo(
    () => [...(snapshot?.recentEvents ?? [])].sort((a, b) => b.tick - a.tick),
    [snapshot],
  );

  const sendCommand = useCallback(async (command: SimulationCommandInput) => {
    if (!runtime || commandBusy) return;
    setCommandBusy(true);
    setCommandError(null);
    setCommandMessage(null);
    const commands: SimulationCommand[] = command.type === 'advance' && command.ticks > 1
      ? Array.from({ length: command.ticks }, () => ({
          ...command, ticks: 1, commandId: crypto.randomUUID(),
        } as SimulationCommand))
      : [{ ...command, commandId: crypto.randomUUID() } as SimulationCommand];
    let accepted = 0;
    let acceptedRevision: number | null = null;
    try {
      for (const item of commands) {
        const result = await runtime.submitCommand(item);
        if (!result.ok) {
          setCommandError(accepted > 0
            ? `Accepted ${accepted} of ${commands.length} tick commands before the API rejected the next command: ${result.error.message}`
            : result.error.message);
          return;
        }
        accepted += 1;
        acceptedRevision = result.value.acceptedAtRevision;
      }
      setCommandMessage(commands.length > 1
        ? `Accepted ${accepted} one-tick commands. The world advances as each durable tick commits.`
        : `Command accepted at revision ${acceptedRevision}. Execution is reflected in a later world update.`);
    } catch {
      setCommandError(accepted > 0
        ? `Accepted ${accepted} tick commands before the connection failed. Check the world revision before retrying.`
        : 'The simulation API could not accept the command. Check the connection and retry.');
    } finally {
      setCommandBusy(false);
    }
  }, [runtime, commandBusy]);

  const inspectDistrict = useCallback((district: DistrictSummary) => {
    void sendCommand({ type: 'inspect_entity', entityId: district.id });
  }, [sendCommand]);

  const connectionState = connection === 'connected' ? 'good' : connection === 'disconnected' ? 'bad' : 'warn';
  const runState = snapshot?.runState ?? 'stopped';

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <a className="brand" href="#overview" onClick={(event) => { event.preventDefault(); setActivePage('overview'); }}>
          <div className="brand-mark" aria-hidden="true">L</div>
          <div><div className="brand-name">LIFE ITSELF</div><div className="brand-sub">SIMULATED REALITY</div></div>
        </a>
        <nav aria-label="Main navigation">
          <div className="nav-label">WORLD SYSTEMS</div>
          <div className="nav-list">
            {navigation.map((item) => (
              <button key={item.id} className={`nav-item ${activePage === item.id ? 'active' : ''}`}
                onClick={() => setActivePage(item.id)} aria-current={activePage === item.id ? 'page' : undefined}>
                <span className="nav-icon" aria-hidden="true">{item.icon}</span>{item.label}
              </button>
            ))}
          </div>
        </nav>
        <div className="sidebar-bottom">
          <div className="connection-heading"><strong>Runtime connection</strong><span className={`connection-state state-${connection}`}><StatusDot state={connectionState}/>{statusLabel(connection)}</span></div>
          <p>{snapshot ? `Revision ${formatTick(snapshot.revision)} · ${formatClock(snapshot)}` : 'Connect the simulation API to load an authoritative world.'}</p>
          {!runtime && <p className="config-hint">Set VITE_SIMULATION_API_URL to the trusted API origin.</p>}
        </div>
      </aside>

      <main className="main">
        <header className="topbar">
          <div><div className="eyebrow">SIMULATED REALITY ENGINE</div><div className="topbar-title">Persistent world management</div></div>
          <div className="top-actions">
            <span className="pill"><StatusDot state={connectionState}/>{statusLabel(connection).toUpperCase()}</span>
            <div className="avatar" aria-label="Guest profile">G</div>
          </div>
        </header>

        <section className="page-heading">
          <div><div className="eyebrow">{page.eyebrow}</div><h1>{page.title}</h1><p className="subtitle">{page.description}</p></div>
          {snapshot && <div className="date-label">{formatClock(snapshot)}<br/>REVISION {formatTick(snapshot.revision)}</div>}
        </section>

        {(commandError || commandMessage) && (
          <div className={`notice ${commandError ? 'notice-error' : 'notice-success'}`} role={commandError ? 'alert' : 'status'}>
            <span>{commandError ? '!' : '✓'}</span><p>{commandError ?? commandMessage}</p>
            <button className="notice-dismiss" aria-label="Dismiss notification" onClick={() => { setCommandError(null); setCommandMessage(null); }}>×</button>
          </div>
        )}

        {!snapshot && (
          <section className="connection-panel">
            <div className="connection-illustration" aria-hidden="true">◈</div>
            <div><div className="eyebrow">{connection === 'connecting' ? 'Establishing connection' : 'Simulation data unavailable'}</div>
              <h2>{connection === 'connecting' ? 'Connecting to the world…' : connection === 'unconfigured' ? 'Connect an authoritative simulation.' : 'The simulation service is unavailable.'}</h2>
              <p>{connection === 'unconfigured'
                ? 'The interface does not invent population, district or event data. Configure the API URL to display a real campaign.'
                : connection === 'connecting'
                  ? 'Waiting for a validated world snapshot and committed event stream.'
                  : 'The API did not return a usable world snapshot. The interface will not substitute fabricated telemetry.'}</p>
              {commandError && <small>{commandError}</small>}
            </div>
          </section>
        )}

        {snapshot && activePage === 'overview' && (
          <>
            <section className="stats-grid" aria-label="Live world metrics">
              <MetricCard label="POPULATION" value={formatTick(snapshot.population.total)} detail={`${formatTick(snapshot.population.active)} active · ${formatTick(snapshot.population.archived)} archived`}/>
              <MetricCard label="DISTRICTS" value={formatTick(snapshot.districts.length)} detail="In current world projection"/>
              <MetricCard label="WORLD REVISION" value={formatTick(snapshot.revision)} detail={`Simulation tick ${formatTick(snapshot.clock.tick)}`}/>
              <MetricCard label="SIMULATION" value={runState.toUpperCase()} detail={lastUpdated ? `Updated ${new Date(lastUpdated).toLocaleTimeString()}` : 'Awaiting updates'}/>
            </section>
            <section className="control-panel">
              <div><div className="eyebrow">SIMULATION CONTROLS</div><strong>{runState === 'running' ? 'World is advancing' : runState === 'paused' ? 'World is paused' : runState === 'faulted' ? 'Runtime fault reported' : 'World is stopped'}</strong><p>Commands are accepted by the API; execution is confirmed by subsequent world revisions.</p></div>
              <div className="control-actions">
                {runState === 'running'
                  ? <button className="secondary-button" disabled={commandBusy || !runtime} onClick={() => void sendCommand({ type: 'pause' })}>Pause</button>
                  : <button className="secondary-button" disabled={commandBusy || !runtime || runState === 'faulted'} onClick={() => void sendCommand({ type: 'resume' })}>Resume</button>}
                <button className="primary-button" disabled={commandBusy || !runtime || runState === 'faulted'} onClick={() => void sendCommand({ type: 'advance', ticks: 1 })}>Advance 1 tick</button>
                <button className="quiet-button" disabled={commandBusy || !runtime} onClick={() => void sendCommand({ type: 'advance', ticks: 24 })}>Advance 24</button>
                <button className="quiet-button" disabled={commandBusy || !runtime} onClick={() => void sendCommand({ type: 'set_speed', multiplier: 2 })}>Set 2× speed</button>
              </div>
            </section>
            <section className="content-grid">
              <article className="panel">
                <div className="panel-heading"><h2>District overview</h2><button className="text-button" onClick={() => setActivePage('districts')}>View all</button></div>
                <DistrictList districts={snapshot.districts.slice(0, 5)} onInspect={inspectDistrict} busy={commandBusy}/>
              </article>
              <article className="panel">
                <div className="panel-heading"><h2>Recent world events</h2><button className="text-button" onClick={() => setActivePage('history')}>View history</button></div>
                <EventList events={recentEvents.slice(0, 5)}/>
              </article>
            </section>
          </>
        )}

        {snapshot && activePage === 'districts' && (
          <section className="panel page-panel"><div className="panel-heading"><h2>District registry</h2><span>{snapshot.districts.length} DISTRICTS</span></div><DistrictList districts={snapshot.districts} onInspect={inspectDistrict} busy={commandBusy}/></section>
        )}

        {snapshot && activePage === 'society' && (
          <section className="stats-grid" aria-label="Population summary">
            <MetricCard label="TOTAL POPULATION" value={formatTick(snapshot.population.total)} detail="Entities in this campaign"/>
            <MetricCard label="ACTIVE POPULATION" value={formatTick(snapshot.population.active)} detail="Currently active"/>
            <MetricCard label="ARCHIVED POPULATION" value={formatTick(snapshot.population.archived)} detail="Archived entities"/>
            <MetricCard label="DISTRICTS" value={formatTick(snapshot.districts.length)} detail="Current geographic projection"/>
          </section>
        )}

        {snapshot && activePage === 'economy' && (
          <section className="page-placeholder"><div className="eyebrow">ECONOMIC PROJECTION</div><h2>Economic telemetry is not in the public snapshot contract.</h2><p>The simulation API currently exposes population, districts and recent events. Household balances, wages, inventories, market prices and business ledgers must be exposed through a separately authorized economic projection before this screen can display them.</p></section>
        )}

        {snapshot && activePage === 'history' && (
          <section className="panel page-panel"><div className="panel-heading"><h2>Recent event journal</h2><span>{recentEvents.length} EVENTS</span></div><EventList events={recentEvents}/></section>
        )}

        {snapshot && activePage === 'campaigns' && (
          <section className="panel campaign-panel">
            <div className="eyebrow">ACTIVE CAMPAIGN</div><h2>{snapshot.campaignId}</h2>
            <div className="campaign-facts"><div><span>Revision</span><strong>{formatTick(snapshot.revision)}</strong></div><div><span>Simulation tick</span><strong>{formatTick(snapshot.clock.tick)}</strong></div><div><span>Clock</span><strong>{formatClock(snapshot)}</strong></div><div><span>Run state</span><strong>{snapshot.runState}</strong></div></div>
            <p>Campaign creation, account ownership and cloud save management require the authenticated campaign service. This view displays only the campaign identity returned by the connected runtime.</p>
          </section>
        )}

        <footer className="footer-note">LIFE ITSELF · AUTHORITATIVE WORLD DATA · SCHEMA VERSION {snapshot?.schemaVersion ?? 1}</footer>
      </main>
    </div>
  );
}
