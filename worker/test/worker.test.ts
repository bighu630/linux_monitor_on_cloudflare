import { describe, expect, it } from 'vitest';
import { extractBearerToken, timingSafeEqual, verifyAgentAuth, verifyDashboardAuth } from '../src/auth';
import { resolveRangeConfig, sanitizeProcessList } from '../src/db';
import { handleApiRequest } from '../src/index';
import type { Env } from '../src/types';

function makeMockEnv(overrides: Partial<Env> = {}): Env {
  return {
    DB: {} as D1Database,
    ASSETS: {} as Fetcher,
    AGENT_TOKEN: 'agent-secret-token',
    DASHBOARD_TOKEN: '',
    ...overrides,
  };
}

describe('auth helpers', () => {
  it('extracts bearer tokens cleanly', () => {
    const req = new Request('https://example.com/api/health', {
      headers: { Authorization: 'Bearer my-token-123' },
    });
    expect(extractBearerToken(req)).toBe('my-token-123');
    expect(extractBearerToken(new Request('https://example.com'))).toBeNull();
  });

  it('compares tokens in constant time', async () => {
    expect(await timingSafeEqual('abc', 'abc')).toBe(true);
    expect(await timingSafeEqual('abc', 'abd')).toBe(false);
    expect(await timingSafeEqual('abc', 'abcd')).toBe(false);
  });

  it('verifies agent and optional dashboard tokens', async () => {
    const env = makeMockEnv({ DASHBOARD_TOKEN: 'dash-secret' });

    const okAgent = new Request('https://example.com/api/agent/poll', {
      headers: { Authorization: 'Bearer agent-secret-token' },
    });
    const badAgent = new Request('https://example.com/api/agent/poll', {
      headers: { Authorization: 'Bearer wrong' },
    });
    expect(await verifyAgentAuth(okAgent, env)).toBe(true);
    expect(await verifyAgentAuth(badAgent, env)).toBe(false);

    const okDash = new Request('https://example.com/api/hosts', {
      headers: { Authorization: 'Bearer dash-secret' },
    });
    expect(await verifyDashboardAuth(okDash, env)).toBe(true);
    expect(await verifyDashboardAuth(badAgent, env)).toBe(false);

    // When DASHBOARD_TOKEN is unset, dashboard access is open
    expect(await verifyDashboardAuth(badAgent, makeMockEnv())).toBe(true);
  });
});

describe('metric range downsampling config', () => {
  it('resolves valid ranges and defaults invalid ones to 6h', () => {
    expect(resolveRangeConfig('1h')).toEqual({ range: '1h', windowSecs: 3600, bucketSecs: 0 });
    expect(resolveRangeConfig('24h')).toEqual({ range: '24h', windowSecs: 86400, bucketSecs: 300 });
    expect(resolveRangeConfig('30d')).toEqual({
      range: '30d',
      windowSecs: 30 * 86400,
      bucketSecs: 7200,
    });
    expect(resolveRangeConfig('unknown')).toEqual({
      range: '6h',
      windowSecs: 6 * 3600,
      bucketSecs: 60,
    });
  });
});

describe('API routing & validation', () => {
  it('responds to /api/health without auth', async () => {
    const res = await handleApiRequest(new Request('https://example.com/api/health'), makeMockEnv());
    expect(res.status).toBe(200);
    const body = (await res.json()) as { ok: boolean };
    expect(body.ok).toBe(true);
  });

  it('rejects unauthenticated agent report with 401', async () => {
    const res = await handleApiRequest(
      new Request('https://example.com/api/agent/report', { method: 'POST', body: '{}' }),
      makeMockEnv(),
    );
    expect(res.status).toBe(401);
  });

  it('rejects invalid agent payload with 400', async () => {
    const res = await handleApiRequest(
      new Request('https://example.com/api/agent/report', {
        method: 'POST',
        headers: { Authorization: 'Bearer agent-secret-token' },
        body: JSON.stringify({ host: { id: '' } }),
      }),
      makeMockEnv(),
    );
    expect(res.status).toBe(400);
  });

  it('rejects invalid log query source with 400', async () => {
    const res = await handleApiRequest(
      new Request('https://example.com/api/hosts/node-1/logs', {
        method: 'POST',
        body: JSON.stringify({ source: 'bash' }),
      }),
      makeMockEnv(),
    );
    expect(res.status).toBe(400);
  });

  it('requires path when log query source is file', async () => {
    const res = await handleApiRequest(
      new Request('https://example.com/api/hosts/node-1/logs', {
        method: 'POST',
        body: JSON.stringify({ source: 'file', params: {} }),
      }),
      makeMockEnv(),
    );
    expect(res.status).toBe(400);
  });
});

describe('top processes sanitization', () => {
  it('caps process list at 50 and sanitizes fields', () => {
    const raw = Array.from({ length: 70 }, (_, i) => ({
      pid: i + 1,
      name: `proc-${i + 1}`,
      user: 'root',
      state: 'R',
      cpu_percent: 12.345,
      mem_bytes: 1048576,
      mem_percent: 3.456,
      cmdline: '/usr/bin/demo --flag',
    }));
    const list = sanitizeProcessList(raw, 50);
    expect(list).toHaveLength(50);
    expect(list[0]).toEqual({
      pid: 1,
      name: 'proc-1',
      user: 'root',
      state: 'R',
      cpu_percent: 12.3,
      mem_bytes: 1048576,
      mem_percent: 3.46,
      cmdline: '/usr/bin/demo --flag',
    });
  });

  it('requires dashboard auth for /api/hosts/:id/processes when DASHBOARD_TOKEN is set', async () => {
    const res = await handleApiRequest(
      new Request('https://example.com/api/hosts/node-1/processes'),
      makeMockEnv({ DASHBOARD_TOKEN: 'dash-secret' }),
    );
    expect(res.status).toBe(401);
  });
});
