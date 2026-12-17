import type {
  CommandAccepted,
  Result,
  SimulationApiError,
  SimulationCommand,
  SimulationRuntimePort,
  WorldSnapshot,
} from '../types/domain-contracts';

export interface HttpSimulationRuntimeOptions {
  readonly baseUrl: string;
  readonly fetchImpl?: typeof fetch;
  readonly eventSourceFactory?: (url: string, options?: EventSourceInit) => EventSource;
}

function apiError(code: string, message: string, retryable = false): SimulationApiError {
  return { code, message, retryable };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isNonEmptyString(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0;
}

function isNonNegativeSafeInteger(value: unknown): value is number {
  return Number.isSafeInteger(value) && typeof value === 'number' && value >= 0;
}

function isDistrictSummary(value: unknown): boolean {
  if (!isRecord(value) || !isNonEmptyString(value.id) || !isNonEmptyString(value.name)) return false;
  if (!isNonNegativeSafeInteger(value.population)) return false;
  if (typeof value.condition !== 'number' || !Number.isFinite(value.condition) ||
      value.condition < 0 || value.condition > 1) return false;
  return ['stable', 'growing', 'declining', 'under_pressure'].includes(String(value.activity));
}

function isWorldEventSummary(value: unknown): boolean {
  return isRecord(value) &&
    isNonEmptyString(value.id) &&
    isNonNegativeSafeInteger(value.tick) &&
    isNonEmptyString(value.category) &&
    isNonEmptyString(value.title) &&
    typeof value.description === 'string' &&
    Array.isArray(value.involvedEntityIds) &&
    value.involvedEntityIds.every(isNonEmptyString);
}

function isWorldSnapshot(value: unknown): value is WorldSnapshot {
  if (!isRecord(value) || value.schemaVersion !== 1) return false;
  if (!isNonEmptyString(value.campaignId)) return false;
  if (!isNonNegativeSafeInteger(value.revision)) return false;
  if (typeof value.capturedAt !== 'string' || !Number.isFinite(Date.parse(value.capturedAt))) return false;
  if (!isRecord(value.clock) ||
      !isNonNegativeSafeInteger(value.clock.tick) ||
      !isNonNegativeSafeInteger(value.clock.day) ||
      !isNonNegativeSafeInteger(value.clock.minuteOfDay) ||
      value.clock.minuteOfDay >= 1440 ||
      !isNonNegativeSafeInteger(value.clock.ticksPerDay) ||
      value.clock.ticksPerDay === 0) return false;
  if (!['stopped', 'paused', 'running', 'faulted'].includes(String(value.runState))) return false;
  const population = value.population;
  if (!isRecord(population) || !['total', 'active', 'archived'].every(
    (key) => isNonNegativeSafeInteger(population[key]),
  )) return false;
  if (!Array.isArray(value.districts) || !value.districts.every(isDistrictSummary)) return false;
  if (!Array.isArray(value.recentEvents) || !value.recentEvents.every(isWorldEventSummary)) return false;
  const districtIds = value.districts.map((district) => (district as Record<string, unknown>).id);
  const eventIds = value.recentEvents.map((event) => (event as Record<string, unknown>).id);
  if (new Set(districtIds).size !== districtIds.length || new Set(eventIds).size !== eventIds.length) return false;
  const clockTick = (value.clock as Record<string, unknown>).tick;
  if (typeof clockTick !== 'number') return false;
  const eventTicks = value.recentEvents.map((event) => (event as Record<string, unknown>).tick as number);
  if (eventTicks.some((tick) => tick > clockTick)) return false;
  return true;
}

function isCommandAccepted(value: unknown): value is CommandAccepted {
  return isRecord(value) && isNonEmptyString(value.commandId) &&
    value.accepted === true && isNonNegativeSafeInteger(value.acceptedAtRevision);
}

export class HttpSimulationRuntimePort implements SimulationRuntimePort {
  private readonly baseUrl: string;
  private readonly fetchImpl: typeof fetch;
  private readonly eventSourceFactory: (url: string, options?: EventSourceInit) => EventSource;

  constructor(options: HttpSimulationRuntimeOptions) {
    const parsed = new URL(options.baseUrl);
    if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') {
      throw new TypeError('Simulation API URL must use HTTP or HTTPS.');
    }
    this.baseUrl = parsed.toString().replace(/\/$/, '');
    this.fetchImpl = options.fetchImpl ?? fetch.bind(globalThis);
    this.eventSourceFactory = options.eventSourceFactory ?? ((url, init) => new EventSource(url, init));
  }

  async getWorldSnapshot(signal?: AbortSignal): Promise<Result<WorldSnapshot>> {
    try {
      const response = await this.fetchImpl(`${this.baseUrl}/v1/world/snapshot`, {
        method: 'GET',
        headers: { Accept: 'application/json' },
        credentials: 'include',
        signal,
      });
      if (!response.ok) return { ok: false, error: await this.readError(response) };
      const payload: unknown = await response.json();
      if (!isWorldSnapshot(payload)) {
        return { ok: false, error: apiError('INVALID_RESPONSE', 'Simulation API returned an invalid world snapshot.') };
      }
      return { ok: true, value: payload };
    } catch (error) {
      if (error instanceof DOMException && error.name === 'AbortError') {
        return { ok: false, error: apiError('ABORTED', 'The snapshot request was cancelled.') };
      }
      return { ok: false, error: apiError('NETWORK_ERROR', 'Unable to reach the simulation API.', true) };
    }
  }

  async submitCommand(
    command: SimulationCommand,
    signal?: AbortSignal,
  ): Promise<Result<CommandAccepted>> {
    try {
      const response = await this.fetchImpl(`${this.baseUrl}/v1/world/commands`, {
        method: 'POST',
        headers: {
          Accept: 'application/json',
          'Content-Type': 'application/json',
          'Idempotency-Key': command.commandId,
        },
        credentials: 'include',
        body: JSON.stringify(command),
        signal,
      });
      if (!response.ok) return { ok: false, error: await this.readError(response) };
      const payload: unknown = await response.json();
      if (!isCommandAccepted(payload) || payload.commandId !== command.commandId) {
        return { ok: false, error: apiError('INVALID_RESPONSE', 'Simulation API returned an invalid command acknowledgement.') };
      }
      return { ok: true, value: payload };
    } catch (error) {
      if (error instanceof DOMException && error.name === 'AbortError') {
        return { ok: false, error: apiError('ABORTED', 'The command request was cancelled.') };
      }
      return { ok: false, error: apiError('NETWORK_ERROR', 'Unable to submit the simulation command.', true) };
    }
  }

  subscribe(
    listener: (snapshot: WorldSnapshot) => void,
    onError?: (error: SimulationApiError) => void,
  ): () => void {
    const source = this.eventSourceFactory(`${this.baseUrl}/v1/world/stream`, { withCredentials: true });
    let closed = false;
    source.onmessage = (event: MessageEvent<string>) => {
      if (closed) return;
      try {
        const payload: unknown = JSON.parse(event.data);
        if (!isWorldSnapshot(payload)) {
          onError?.(apiError('INVALID_STREAM_EVENT', 'Simulation stream emitted an invalid world snapshot.'));
          return;
        }
        listener(payload);
      } catch {
        onError?.(apiError('INVALID_STREAM_EVENT', 'Simulation stream emitted malformed JSON.'));
      }
    };
    source.onerror = () => {
      if (!closed) onError?.(apiError('STREAM_DISCONNECTED', 'Simulation event stream disconnected.', true));
    };
    return () => {
      if (closed) return;
      closed = true;
      source.close();
    };
  }

  private async readError(response: Response): Promise<SimulationApiError> {
    try {
      const payload: unknown = await response.json();
      if (isRecord(payload) && isRecord(payload.error) &&
          typeof payload.error.code === 'string' && typeof payload.error.message === 'string') {
        return apiError(
          payload.error.code,
          payload.error.message,
          payload.error.retryable === true,
        );
      }
    } catch {
      // Fall through to the stable HTTP error contract.
    }
    return apiError(
      `HTTP_${response.status}`,
      `Simulation API request failed with HTTP ${response.status}.`,
      response.status >= 500 || response.status === 429,
    );
  }
}

export function createConfiguredSimulationRuntime(): HttpSimulationRuntimePort | null {
  const baseUrl = import.meta.env.VITE_SIMULATION_API_URL;
  return baseUrl ? new HttpSimulationRuntimePort({ baseUrl }) : null;
}
