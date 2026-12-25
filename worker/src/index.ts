import { isDashboardAuthRequired, verifyAgentAuth, verifyDashboardAuth } from './auth';
import {
  claimPendingLogQueries,
  cleanupOldData,
  completeLogQuery,
  createLogQuery,
  deleteHost,
  getHostMetrics,
  getHostProcesses,
  getLogQuery,
  listHostsWithLatest,
  listLogQueries,
  upsertHostAndInsertMetric,
} from './db';
import type { Env, LogQueryParams, LogResultPayload, ReportPayload } from './types';

const ALLOWED_LOG_SOURCES = new Set(['journalctl', 'dmesg', 'file']);

function json(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: {
      'Content-Type': 'application/json; charset=utf-8',
      'Cache-Control': 'no-store',
    },
  });
}

async function parseJson<T>(request: Request): Promise<T | null> {
  try {
    return (await request.json()) as T;
  } catch {
    return null;
  }
}

export async function handleApiRequest(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  const path = url.pathname;
  const method = request.method.toUpperCase();

  // Public health check
  if (method === 'GET' && path === '/api/health') {
    return json({ ok: true, ts: Math.floor(Date.now() / 1000) });
  }

  // Dashboard auth status check
  if (method === 'GET' && path === '/api/auth/status') {
    const authRequired = isDashboardAuthRequired(env);
    const authenticated = await verifyDashboardAuth(request, env);
    return json({ authRequired, authenticated });
  }

  // ---------------- Agent endpoints ----------------
  if (path.startsWith('/api/agent/')) {
    if (!(await verifyAgentAuth(request, env))) {
      return json({ error: 'Unauthorized agent token' }, 401);
    }

    if (method === 'POST' && path === '/api/agent/report') {
      const body = await parseJson<ReportPayload>(request);
      if (!body?.host?.id || !body?.host?.name || !body?.metrics) {
        return json({ error: 'Invalid report payload' }, 400);
      }
      const ip = request.headers.get('CF-Connecting-IP') ?? '';
      await upsertHostAndInsertMetric(env.DB, body.host, body.metrics, ip);
      const queries = await claimPendingLogQueries(env.DB, body.host.id);
      return json({ ok: true, queries });
    }

    if (method === 'GET' && path === '/api/agent/poll') {
      const hostId = url.searchParams.get('host_id')?.trim();
      if (!hostId) {
        return json({ error: 'host_id is required' }, 400);
      }
      const queries = await claimPendingLogQueries(env.DB, hostId);
      return json({ ok: true, queries });
    }

    if (method === 'POST' && path === '/api/agent/log-result') {
      const body = await parseJson<LogResultPayload>(request);
      if (!body?.query_id || !body?.host_id || typeof body.ok !== 'boolean') {
        return json({ error: 'Invalid log result payload' }, 400);
      }
      const updated = await completeLogQuery(env.DB, body);
      return json({ ok: true, updated });
    }

    return json({ error: 'Not found' }, 404);
  }

  // ---------------- Dashboard endpoints ----------------
  if (!(await verifyDashboardAuth(request, env))) {
    return json({ error: 'Unauthorized' }, 401);
  }

  // GET /api/hosts
  if (method === 'GET' && path === '/api/hosts') {
    const threshold = Math.max(15, parseInt(env.ONLINE_THRESHOLD_SECS ?? '90', 10) || 90);
    const hosts = await listHostsWithLatest(env.DB, threshold);
    return json({ hosts, server_ts: Math.floor(Date.now() / 1000) });
  }

  // DELETE /api/hosts/:id
  const hostDeleteMatch = /^\/api\/hosts\/([^/]+)$/.exec(path);
  if (method === 'DELETE' && hostDeleteMatch) {
    const hostId = decodeURIComponent(hostDeleteMatch[1]);
    const deleted = await deleteHost(env.DB, hostId);
    if (!deleted) {
      return json({ error: 'Host not found' }, 404);
    }
    return json({ ok: true });
  }

  // GET /api/hosts/:id/metrics?range=1h|6h|24h|7d|30d
  const metricsMatch = /^\/api\/hosts\/([^/]+)\/metrics$/.exec(path);
  if (method === 'GET' && metricsMatch) {
    const hostId = decodeURIComponent(metricsMatch[1]);
    const range = url.searchParams.get('range');
    const data = await getHostMetrics(env.DB, hostId, range);
    return json({ host_id: hostId, ...data });
  }

  // GET /api/hosts/:id/processes
  const procsMatch = /^\/api\/hosts\/([^/]+)\/processes$/.exec(path);
  if (method === 'GET' && procsMatch) {
    const hostId = decodeURIComponent(procsMatch[1]);
    const data = await getHostProcesses(env.DB, hostId);
    if (!data) {
      return json({ error: 'Host not found' }, 404);
    }
    return json(data);
  }

  // GET / POST /api/hosts/:id/logs
  const hostLogsMatch = /^\/api\/hosts\/([^/]+)\/logs$/.exec(path);
  if (hostLogsMatch) {
    const hostId = decodeURIComponent(hostLogsMatch[1]);
    if (method === 'GET') {
      const limit = parseInt(url.searchParams.get('limit') ?? '20', 10) || 20;
      const queries = await listLogQueries(env.DB, hostId, limit);
      return json({ queries });
    }
    if (method === 'POST') {
      const body = await parseJson<{ source?: string; params?: LogQueryParams }>(request);
      const source = body?.source?.trim() ?? '';
      if (!ALLOWED_LOG_SOURCES.has(source)) {
        return json({ error: "source must be 'journalctl', 'dmesg', or 'file'" }, 400);
      }
      if (source === 'file' && !body?.params?.path?.trim()) {
        return json({ error: 'params.path is required when source is file' }, 400);
      }
      try {
        const query = await createLogQuery(env.DB, hostId, source, body?.params ?? {});
        return json({ query }, 201);
      } catch (err) {
        if (err instanceof Error && err.message === 'HOST_NOT_FOUND') {
          return json({ error: 'Host not found' }, 404);
        }
        throw err;
      }
    }
  }

  // GET /api/logs/:queryId
  const singleLogMatch = /^\/api\/logs\/([^/]+)$/.exec(path);
  if (method === 'GET' && singleLogMatch) {
    const queryId = decodeURIComponent(singleLogMatch[1]);
    const query = await getLogQuery(env.DB, queryId);
    if (!query) {
      return json({ error: 'Log query not found' }, 404);
    }
    return json({ query });
  }

  return json({ error: 'Not found' }, 404);
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    if (url.pathname.startsWith('/api/')) {
      try {
        return await handleApiRequest(request, env);
      } catch (err) {
        const message = err instanceof Error ? err.message : 'Internal server error';
        console.error('[worker] API error:', message);
        return json({ error: 'Internal server error' }, 500);
      }
    }

    if (env.ASSETS) {
      return env.ASSETS.fetch(request);
    }
    return new Response('Static assets binding not configured', { status: 404 });
  },

  async scheduled(_controller: ScheduledController, env: Env, ctx: ExecutionContext): Promise<void> {
    const retentionDays = parseInt(env.RETENTION_DAYS ?? '30', 10) || 30;
    const logRetentionDays = parseInt(env.LOG_RETENTION_DAYS ?? '7', 10) || 7;
    ctx.waitUntil(cleanupOldData(env.DB, retentionDays, logRetentionDays));
  },
};
