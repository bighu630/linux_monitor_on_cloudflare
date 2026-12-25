-- Store latest Top 50 CPU and Top 50 Memory processes snapshot per host

ALTER TABLE hosts ADD COLUMN top_cpu_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE hosts ADD COLUMN top_mem_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE hosts ADD COLUMN top_procs_ts INTEGER NOT NULL DEFAULT 0;
