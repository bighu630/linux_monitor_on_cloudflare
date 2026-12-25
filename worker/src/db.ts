import type {
  DiskMetric,
  HostInfoPayload,
  HostProcessesView,
  HostWithLatest,
  LogQueryAgentTask,
  LogQueryParams,
  LogQueryView,
  LogResultPayload,
  MetricRange,
  MetricSeriesPoint,
  MetricsPayload,
  ProcessMetric,
} from './types';

const RANGE_CONFIG: Record<MetricRange, { windowSecs: number; bucketSecs: number }> = {
  '1h': { windowSecs: 3600, bucketSecs: 0 },
  '6h': { windowSecs: 6 * 3600, bucketSecs: 60 },
  '24h': { windowSecs: 24 * 3600, bucketSecs: 300 },
  '7d': { windowSecs: 7 * 86400, bucketSecs: 1800 },
  '30d': { windowSecs: 30 * 86400, bucketSecs: 7200 },
};

export function resolveRangeConfig(range: string | null): {
  range: MetricRange;
  windowSecs: number;
  bucketSecs: number;
} {
  if (range && range in RANGE_CONFIG) {
    const key = range as MetricRange;
    return { range: key, ...RANGE_CONFIG[key] };
  }
  return { range: '6h', ...RANGE_CONFIG['6h'] };
}

function nowSecs(): number {
  return Math.floor(Date.now() / 1000);
}

function safeJsonParse<T>(raw: string | null | undefined, fallback: T): T {
  if (!raw) return fallback;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

export function sanitizeProcessList(raw: unknown, limit = 50): ProcessMetric[] {
  if (!Array.isArray(raw)) return [];
  const out: ProcessMetric[] = [];
  for (const item of raw) {
    if (out.length >= limit) break;
    if (!item || typeof item !== 'object') continue;
    const r = item as Record<string, unknown>;
    const pid = Math.max(0, Math.floor(Number(r.pid) || 0));
    out.push({
      pid,
      name: String(r.name ?? '').slice(0, 64),
      user: String(r.user ?? '').slice(0, 32),
      state: String(r.state ?? '').slice(0, 4),
      cpu_percent: Math.max(0, Math.round((Number(r.cpu_percent) || 0) * 10) / 10),
      mem_bytes: Math.max(0, Math.floor(Number(r.mem_bytes) || 0)),
      mem_percent: Math.max(0, Math.round((Number(r.mem_percent) || 0) * 100) / 100),
      cmdline: String(r.cmdline ?? '').slice(0, 180),
    });
  }
  return out;
}

export async function upsertHostAndInsertMetric(
  db: D1Database,
  host: HostInfoPayload,
  m: MetricsPayload,
  ipAddress: string,
): Promise<void> {
  const now = nowSecs();
  const metricTs =
    typeof m.ts === 'number' && Number.isFinite(m.ts) && Math.abs(m.ts - now) < 3600
      ? Math.floor(m.ts)
      : now;

  const tagsJson = JSON.stringify(Array.isArray(host.tags) ? host.tags.slice(0, 16) : []);
  const disksJson = JSON.stringify(Array.isArray(m.disks) ? m.disks.slice(0, 32) : []);
  const hasProcs = Array.isArray(m.top_cpu) || Array.isArray(m.top_mem);
  const topCpuJson = JSON.stringify(sanitizeProcessList(m.top_cpu, 50));
  const topMemJson = JSON.stringify(sanitizeProcessList(m.top_mem, 50));
  const topProcsTs = hasProcs ? metricTs : 0;

  const upsertHost = db
    .prepare(
      `INSERT INTO hosts (
        id, name, os, kernel, arch, cpu_cores, mem_total_bytes,
        agent_version, ip_address, tags_json, last_seen_at, created_at,
        top_cpu_json, top_mem_json, top_procs_ts
      ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12, ?13, ?14)
      ON CONFLICT(id) DO UPDATE SET
        name = excluded.name,
        os = excluded.os,
        kernel = excluded.kernel,
        arch = excluded.arch,
        cpu_cores = excluded.cpu_cores,
        mem_total_bytes = excluded.mem_total_bytes,
        agent_version = excluded.agent_version,
        ip_address = excluded.ip_address,
        tags_json = excluded.tags_json,
        last_seen_at = excluded.last_seen_at,
        top_cpu_json = CASE WHEN excluded.top_procs_ts > 0 THEN excluded.top_cpu_json ELSE hosts.top_cpu_json END,
        top_mem_json = CASE WHEN excluded.top_procs_ts > 0 THEN excluded.top_mem_json ELSE hosts.top_mem_json END,
        top_procs_ts = CASE WHEN excluded.top_procs_ts > 0 THEN excluded.top_procs_ts ELSE hosts.top_procs_ts END`,
    )
    .bind(
      host.id,
      host.name,
      host.os ?? '',
      host.kernel ?? '',
      host.arch ?? '',
      Math.max(1, Math.floor(host.cpu_cores ?? 1)),
      Math.max(0, Math.floor(host.mem_total_bytes ?? m.mem_total_bytes ?? 0)),
      host.agent_version ?? '',
      ipAddress,
      tagsJson,
      now,
      topCpuJson,
      topMemJson,
      topProcsTs,
    );

  const insertMetric = db
    .prepare(
      `INSERT INTO metrics (
        host_id, ts, cpu_percent, load_1, load_5, load_15,
        mem_used_bytes, mem_total_bytes, swap_used_bytes, swap_total_bytes,
        disk_used_bytes, disk_total_bytes, disks_json,
        net_rx_bps, net_tx_bps, net_rx_total, net_tx_total,
        uptime_secs, procs_running, procs_total
      ) VALUES (
        ?1, ?2, ?3, ?4, ?5, ?6,
        ?7, ?8, ?9, ?10,
        ?11, ?12, ?13,
        ?14, ?15, ?16, ?17,
        ?18, ?19, ?20
      )`,
    )
    .bind(
      host.id,
      metricTs,
      Number(m.cpu_percent) || 0,
      Number(m.load_1) || 0,
      Number(m.load_5) || 0,
      Number(m.load_15) || 0,
      Math.max(0, Math.floor(Number(m.mem_used_bytes) || 0)),
      Math.max(0, Math.floor(Number(m.mem_total_bytes) || 0)),
      Math.max(0, Math.floor(Number(m.swap_used_bytes) || 0)),
      Math.max(0, Math.floor(Number(m.swap_total_bytes) || 0)),
      Math.max(0, Math.floor(Number(m.disk_used_bytes) || 0)),
      Math.max(0, Math.floor(Number(m.disk_total_bytes) || 0)),
      disksJson,
      Number(m.net_rx_bps) || 0,
      Number(m.net_tx_bps) || 0,
      Math.max(0, Math.floor(Number(m.net_rx_total) || 0)),
      Math.max(0, Math.floor(Number(m.net_tx_total) || 0)),
      Math.max(0, Math.floor(Number(m.uptime_secs) || 0)),
      Math.max(0, Math.floor(Number(m.procs_running) || 0)),
      Math.max(0, Math.floor(Number(m.procs_total) || 0)),
    );

  await db.batch([upsertHost, insertMetric]);
}

export async function claimPendingLogQueries(
  db: D1Database,
  hostId: string,
): Promise<LogQueryAgentTask[]> {
  const now = nowSecs();
  const staleCutoff = now - 300;

  // Expire stuck queries older than 5 minutes before claiming new ones.
  await db
    .prepare(
      `UPDATE log_queries
       SET status = 'timeout', error = 'Agent did not respond within 5 minutes', updated_at = ?1
       WHERE host_id = ?2 AND status IN ('pending', 'running') AND created_at < ?3`,
    )
    .bind(now, hostId, staleCutoff)
    .run();

  const { results } = await db
    .prepare(
      `SELECT id, source, params_json
       FROM log_queries
       WHERE host_id = ?1 AND status = 'pending'
       ORDER BY created_at ASC
       LIMIT 5`,
    )
    .bind(hostId)
    .all<{ id: string; source: string; params_json: string }>();

  if (!results || results.length === 0) {
    return [];
  }

  const updates = results.map((row) =>
    db
      .prepare(
        `UPDATE log_queries
         SET status = 'running', updated_at = ?1
         WHERE id = ?2 AND status = 'pending'`,
      )
      .bind(now, row.id),
  );
  await db.batch(updates);

  return results.map((row) => ({
    id: row.id,
    source: row.source,
    params: safeJsonParse<LogQueryParams>(row.params_json, {}),
  }));
}

export async function completeLogQuery(
  db: D1Database,
  payload: LogResultPayload,
): Promise<boolean> {
  const now = nowSecs();
  const status = payload.ok ? 'completed' : 'failed';
  const output = typeof payload.output === 'string' ? payload.output.slice(0, 512 * 1024) : '';
  const error = payload.error ? String(payload.error).slice(0, 2000) : null;
  const truncated = payload.truncated ? 1 : 0;

  const res = await db
    .prepare(
      `UPDATE log_queries
       SET status = ?1, output = ?2, error = ?3, truncated = ?4, updated_at = ?5
       WHERE id = ?6 AND host_id = ?7`,
    )
    .bind(status, output, error, truncated, now, payload.query_id, payload.host_id)
    .run();

  return (res.meta?.changes ?? 0) > 0;
}

export async function listHostsWithLatest(
  db: D1Database,
  onlineThresholdSecs: number,
): Promise<HostWithLatest[]> {
  const now = nowSecs();
  const { results } = await db
    .prepare(
      `SELECT
        h.id, h.name, h.os, h.kernel, h.arch, h.cpu_cores, h.mem_total_bytes,
        h.agent_version, h.ip_address, h.tags_json, h.last_seen_at, h.created_at,
        m.ts AS m_ts, m.cpu_percent AS m_cpu_percent,
        m.load_1 AS m_load_1, m.load_5 AS m_load_5, m.load_15 AS m_load_15,
        m.mem_used_bytes AS m_mem_used_bytes, m.mem_total_bytes AS m_mem_total_bytes,
        m.swap_used_bytes AS m_swap_used_bytes, m.swap_total_bytes AS m_swap_total_bytes,
        m.disk_used_bytes AS m_disk_used_bytes, m.disk_total_bytes AS m_disk_total_bytes,
        m.disks_json AS m_disks_json,
        m.net_rx_bps AS m_net_rx_bps, m.net_tx_bps AS m_net_tx_bps,
        m.net_rx_total AS m_net_rx_total, m.net_tx_total AS m_net_tx_total,
        m.uptime_secs AS m_uptime_secs,
        m.procs_running AS m_procs_running, m.procs_total AS m_procs_total
      FROM hosts h
      LEFT JOIN metrics m ON m.id = (
        SELECT id FROM metrics WHERE host_id = h.id ORDER BY ts DESC, id DESC LIMIT 1
      )
      ORDER BY h.name ASC`,
    )
    .all<Record<string, unknown>>();

  return (results ?? []).map((r) => {
    const lastSeen = Number(r.last_seen_at) || 0;
    const hasLatest = r.m_ts !== null && r.m_ts !== undefined;
    return {
      id: String(r.id),
      name: String(r.name),
      os: String(r.os ?? ''),
      kernel: String(r.kernel ?? ''),
      arch: String(r.arch ?? ''),
      cpu_cores: Number(r.cpu_cores) || 1,
      mem_total_bytes: Number(r.mem_total_bytes) || 0,
      agent_version: String(r.agent_version ?? ''),
      ip_address: String(r.ip_address ?? ''),
      tags: safeJsonParse<string[]>(r.tags_json as string, []),
      last_seen_at: lastSeen,
      created_at: Number(r.created_at) || 0,
      online: now - lastSeen <= onlineThresholdSecs,
      latest: hasLatest
        ? {
            ts: Number(r.m_ts),
            cpu_percent: Number(r.m_cpu_percent) || 0,
            load_1: Number(r.m_load_1) || 0,
            load_5: Number(r.m_load_5) || 0,
            load_15: Number(r.m_load_15) || 0,
            mem_used_bytes: Number(r.m_mem_used_bytes) || 0,
            mem_total_bytes: Number(r.m_mem_total_bytes) || 0,
            swap_used_bytes: Number(r.m_swap_used_bytes) || 0,
            swap_total_bytes: Number(r.m_swap_total_bytes) || 0,
            disk_used_bytes: Number(r.m_disk_used_bytes) || 0,
            disk_total_bytes: Number(r.m_disk_total_bytes) || 0,
            disks: safeJsonParse<DiskMetric[]>(r.m_disks_json as string, []),
            net_rx_bps: Number(r.m_net_rx_bps) || 0,
            net_tx_bps: Number(r.m_net_tx_bps) || 0,
            net_rx_total: Number(r.m_net_rx_total) || 0,
            net_tx_total: Number(r.m_net_tx_total) || 0,
            uptime_secs: Number(r.m_uptime_secs) || 0,
            procs_running: Number(r.m_procs_running) || 0,
            procs_total: Number(r.m_procs_total) || 0,
          }
        : null,
    };
  });
}

export async function getHostMetrics(
  db: D1Database,
  hostId: string,
  rangeParam: string | null,
): Promise<{ range: MetricRange; points: MetricSeriesPoint[] }> {
  const { range, windowSecs, bucketSecs } = resolveRangeConfig(rangeParam);
  const cutoff = nowSecs() - windowSecs;

  let rows: Record<string, unknown>[];
  if (bucketSecs === 0) {
    const res = await db
      .prepare(
        `SELECT
          ts, cpu_percent, load_1, load_5, load_15,
          mem_used_bytes, mem_total_bytes,
          swap_used_bytes, swap_total_bytes,
          disk_used_bytes, disk_total_bytes,
          net_rx_bps, net_tx_bps, uptime_secs
        FROM metrics
        WHERE host_id = ?1 AND ts >= ?2
        ORDER BY ts ASC
        LIMIT 600`,
      )
      .bind(hostId, cutoff)
      .all<Record<string, unknown>>();
    rows = res.results ?? [];
  } else {
    const res = await db
      .prepare(
        `SELECT
          (CAST(ts / ?3 AS INTEGER) * ?3) AS ts,
          ROUND(AVG(cpu_percent), 2) AS cpu_percent,
          ROUND(AVG(load_1), 2) AS load_1,
          ROUND(AVG(load_5), 2) AS load_5,
          ROUND(AVG(load_15), 2) AS load_15,
          CAST(AVG(mem_used_bytes) AS INTEGER) AS mem_used_bytes,
          CAST(MAX(mem_total_bytes) AS INTEGER) AS mem_total_bytes,
          CAST(AVG(swap_used_bytes) AS INTEGER) AS swap_used_bytes,
          CAST(MAX(swap_total_bytes) AS INTEGER) AS swap_total_bytes,
          CAST(AVG(disk_used_bytes) AS INTEGER) AS disk_used_bytes,
          CAST(MAX(disk_total_bytes) AS INTEGER) AS disk_total_bytes,
          ROUND(AVG(net_rx_bps), 1) AS net_rx_bps,
          ROUND(AVG(net_tx_bps), 1) AS net_tx_bps,
          CAST(MAX(uptime_secs) AS INTEGER) AS uptime_secs
        FROM metrics
        WHERE host_id = ?1 AND ts >= ?2
        GROUP BY CAST(ts / ?3 AS INTEGER)
        ORDER BY ts ASC
        LIMIT 600`,
      )
      .bind(hostId, cutoff, bucketSecs)
      .all<Record<string, unknown>>();
    rows = res.results ?? [];
  }

  const points: MetricSeriesPoint[] = rows.map((r) => {
    const memUsed = Number(r.mem_used_bytes) || 0;
    const memTotal = Number(r.mem_total_bytes) || 0;
    const swapUsed = Number(r.swap_used_bytes) || 0;
    const swapTotal = Number(r.swap_total_bytes) || 0;
    return {
      ts: Number(r.ts),
      cpu_percent: Number(r.cpu_percent) || 0,
      load_1: Number(r.load_1) || 0,
      load_5: Number(r.load_5) || 0,
      load_15: Number(r.load_15) || 0,
      mem_used_bytes: memUsed,
      mem_total_bytes: memTotal,
      mem_percent: memTotal > 0 ? Math.round((memUsed / memTotal) * 10000) / 100 : 0,
      swap_used_bytes: swapUsed,
      swap_total_bytes: swapTotal,
      swap_percent: swapTotal > 0 ? Math.round((swapUsed / swapTotal) * 10000) / 100 : 0,
      disk_used_bytes: Number(r.disk_used_bytes) || 0,
      disk_total_bytes: Number(r.disk_total_bytes) || 0,
      net_rx_bps: Number(r.net_rx_bps) || 0,
      net_tx_bps: Number(r.net_tx_bps) || 0,
      uptime_secs: Number(r.uptime_secs) || 0,
    };
  });

  return { range, points };
}

export async function createLogQuery(
  db: D1Database,
  hostId: string,
  source: string,
  params: LogQueryParams,
): Promise<LogQueryView> {
  const host = await db
    .prepare('SELECT id FROM hosts WHERE id = ?1')
    .bind(hostId)
    .first<{ id: string }>();
  if (!host) {
    throw new Error('HOST_NOT_FOUND');
  }

  const id = crypto.randomUUID();
  const now = nowSecs();
  const cleanParams: LogQueryParams = {
    unit: params.unit?.trim() || undefined,
    path: params.path?.trim() || undefined,
    lines: Math.min(2000, Math.max(1, Math.floor(Number(params.lines) || 100))),
    since: params.since?.trim() || undefined,
    grep: params.grep?.trim() || undefined,
    level: params.level?.trim() || undefined,
  };

  await db
    .prepare(
      `INSERT INTO log_queries (id, host_id, source, params_json, status, created_at, updated_at)
       VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?5)`,
    )
    .bind(id, hostId, source, JSON.stringify(cleanParams), now)
    .run();

  return {
    id,
    host_id: hostId,
    source,
    params: cleanParams,
    status: 'pending',
    output: '',
    error: null,
    truncated: false,
    created_at: now,
    updated_at: now,
  };
}

function mapLogQueryRow(r: Record<string, unknown>): LogQueryView {
  return {
    id: String(r.id),
    host_id: String(r.host_id),
    source: String(r.source),
    params: safeJsonParse<LogQueryParams>(r.params_json as string, {}),
    status: String(r.status),
    output: String(r.output ?? ''),
    error: r.error ? String(r.error) : null,
    truncated: Boolean(r.truncated),
    created_at: Number(r.created_at) || 0,
    updated_at: Number(r.updated_at) || 0,
  };
}

export async function listLogQueries(
  db: D1Database,
  hostId: string,
  limit = 20,
): Promise<LogQueryView[]> {
  const safeLimit = Math.min(50, Math.max(1, Math.floor(limit)));
  const { results } = await db
    .prepare(
      `SELECT id, host_id, source, params_json, status, output, error, truncated, created_at, updated_at
       FROM log_queries
       WHERE host_id = ?1
       ORDER BY created_at DESC
       LIMIT ?2`,
    )
    .bind(hostId, safeLimit)
    .all<Record<string, unknown>>();
  return (results ?? []).map(mapLogQueryRow);
}

export async function getLogQuery(db: D1Database, queryId: string): Promise<LogQueryView | null> {
  const row = await db
    .prepare(
      `SELECT id, host_id, source, params_json, status, output, error, truncated, created_at, updated_at
       FROM log_queries
       WHERE id = ?1`,
    )
    .bind(queryId)
    .first<Record<string, unknown>>();
  return row ? mapLogQueryRow(row) : null;
}

export async function deleteHost(db: D1Database, hostId: string): Promise<boolean> {
  const [hostRes] = await db.batch([
    db.prepare('DELETE FROM hosts WHERE id = ?1').bind(hostId),
    db.prepare('DELETE FROM metrics WHERE host_id = ?1').bind(hostId),
    db.prepare('DELETE FROM log_queries WHERE host_id = ?1').bind(hostId),
  ]);
  return (hostRes.meta?.changes ?? 0) > 0;
}

export async function cleanupOldData(
  db: D1Database,
  retentionDays: number,
  logRetentionDays: number,
): Promise<void> {
  const now = nowSecs();
  const metricCutoff = now - Math.max(1, retentionDays) * 86400;
  const logCutoff = now - Math.max(1, logRetentionDays) * 86400;
  const staleCutoff = now - 300;

  await db.batch([
    db.prepare('DELETE FROM metrics WHERE ts < ?1').bind(metricCutoff),
    db.prepare('DELETE FROM log_queries WHERE created_at < ?1').bind(logCutoff),
    db
      .prepare(
        `UPDATE log_queries
         SET status = 'timeout', error = 'Query expired', updated_at = ?1
         WHERE status IN ('pending', 'running') AND created_at < ?2`,
      )
      .bind(now, staleCutoff),
  ]);
}

export async function getHostProcesses(
  db: D1Database,
  hostId: string,
): Promise<HostProcessesView | null> {
  const row = await db
    .prepare(
      `SELECT id, top_cpu_json, top_mem_json, top_procs_ts
       FROM hosts
       WHERE id = ?1`,
    )
    .bind(hostId)
    .first<Record<string, unknown>>();
  if (!row) return null;
  return {
    host_id: String(row.id),
    ts: Number(row.top_procs_ts) || 0,
    top_cpu: safeJsonParse<ProcessMetric[]>(row.top_cpu_json as string, []),
    top_mem: safeJsonParse<ProcessMetric[]>(row.top_mem_json as string, []),
  };
}
