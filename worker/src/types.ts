export interface Env {
  DB: D1Database;
  ASSETS: Fetcher;
  AGENT_TOKEN: string;
  DASHBOARD_TOKEN?: string;
  RETENTION_DAYS?: string;
  LOG_RETENTION_DAYS?: string;
  ONLINE_THRESHOLD_SECS?: string;
}

export interface HostInfoPayload {
  id: string;
  name: string;
  os?: string;
  kernel?: string;
  arch?: string;
  cpu_cores?: number;
  mem_total_bytes?: number;
  agent_version?: string;
  tags?: string[];
}

export interface DiskMetric {
  mount: string;
  fs_type: string;
  used_bytes: number;
  total_bytes: number;
  percent: number;
}

export interface ProcessMetric {
  pid: number;
  name: string;
  user: string;
  state: string;
  cpu_percent: number;
  mem_bytes: number;
  mem_percent: number;
  cmdline: string;
}

export interface HostProcessesView {
  host_id: string;
  ts: number;
  top_cpu: ProcessMetric[];
  top_mem: ProcessMetric[];
}

export interface MetricsPayload {
  ts?: number;
  cpu_percent: number;
  load_1: number;
  load_5: number;
  load_15: number;
  mem_used_bytes: number;
  mem_total_bytes: number;
  swap_used_bytes: number;
  swap_total_bytes: number;
  disk_used_bytes: number;
  disk_total_bytes: number;
  disks?: DiskMetric[];
  net_rx_bps: number;
  net_tx_bps: number;
  net_rx_total?: number;
  net_tx_total?: number;
  uptime_secs: number;
  procs_running?: number;
  procs_total?: number;
  top_cpu?: ProcessMetric[];
  top_mem?: ProcessMetric[];
}

export interface ReportPayload {
  host: HostInfoPayload;
  metrics: MetricsPayload;
}

export interface LogQueryParams {
  unit?: string;
  path?: string;
  lines?: number;
  since?: string;
  grep?: string;
  level?: string;
}

export interface LogQueryAgentTask {
  id: string;
  source: string;
  params: LogQueryParams;
}

export interface LogResultPayload {
  query_id: string;
  host_id: string;
  ok: boolean;
  output?: string;
  error?: string | null;
  truncated?: boolean;
}

export type MetricRange = '1h' | '6h' | '24h' | '7d' | '30d';

export interface HostWithLatest {
  id: string;
  name: string;
  os: string;
  kernel: string;
  arch: string;
  cpu_cores: number;
  mem_total_bytes: number;
  agent_version: string;
  ip_address: string;
  tags: string[];
  last_seen_at: number;
  created_at: number;
  online: boolean;
  latest: {
    ts: number;
    cpu_percent: number;
    load_1: number;
    load_5: number;
    load_15: number;
    mem_used_bytes: number;
    mem_total_bytes: number;
    swap_used_bytes: number;
    swap_total_bytes: number;
    disk_used_bytes: number;
    disk_total_bytes: number;
    disks: DiskMetric[];
    net_rx_bps: number;
    net_tx_bps: number;
    net_rx_total: number;
    net_tx_total: number;
    uptime_secs: number;
    procs_running: number;
    procs_total: number;
  } | null;
}

export interface MetricSeriesPoint {
  ts: number;
  cpu_percent: number;
  load_1: number;
  load_5: number;
  load_15: number;
  mem_used_bytes: number;
  mem_total_bytes: number;
  mem_percent: number;
  swap_used_bytes: number;
  swap_total_bytes: number;
  swap_percent: number;
  disk_used_bytes: number;
  disk_total_bytes: number;
  net_rx_bps: number;
  net_tx_bps: number;
  uptime_secs: number;
}

export interface LogQueryView {
  id: string;
  host_id: string;
  source: string;
  params: LogQueryParams;
  status: string;
  output: string;
  error: string | null;
  truncated: boolean;
  created_at: number;
  updated_at: number;
}
