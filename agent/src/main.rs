mod client;
mod config;
mod logs;
mod metrics;
mod procs;

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use client::ApiClient;
use config::{Config, AGENT_VERSION};
use logs::LogQueryRequest;
use metrics::MetricsCollector;

static RUNNING: AtomicBool = AtomicBool::new(true);

extern "C" fn handle_signal(_sig: libc::c_int) {
    RUNNING.store(false, Ordering::SeqCst);
}

fn install_signal_handlers() {
    unsafe {
        libc::signal(
            libc::SIGINT,
            handle_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_signal as *const () as libc::sighandler_t,
        );
    }
}

fn process_queries(cfg: &Config, client: &ApiClient, queries: Vec<LogQueryRequest>) {
    for q in queries {
        eprintln!(
            "[agent] executing log query id={} source={}",
            q.id, q.source
        );
        let res = logs::execute_query(
            &cfg.host_id,
            &q,
            &cfg.allow_log_sources,
            &cfg.allow_log_dirs,
            cfg.log_max_bytes,
        );
        if let Err(err) = client.send_log_result(&res) {
            eprintln!("[agent] failed to submit log query {}: {}", q.id, err);
        }
    }
}

fn main() {
    let cfg = match Config::load() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("error: {}", err);
            std::process::exit(2);
        }
    };

    install_signal_handlers();

    let client = ApiClient::new(&cfg);
    let mut collector = MetricsCollector::new();
    let host_info = collector.host_info(&cfg);

    eprintln!(
        "[agent] linux-monitor-agent v{} started | host_id={} name={} interval={}s poll={}s server={}",
        AGENT_VERSION,
        cfg.host_id,
        cfg.host_name,
        cfg.report_interval_secs,
        cfg.poll_interval_secs,
        cfg.server_url
    );

    // Brief warm-up so the initial CPU delta is accurate.
    thread::sleep(Duration::from_millis(250));

    let report_every = Duration::from_secs(cfg.report_interval_secs);
    let poll_every = Duration::from_secs(cfg.poll_interval_secs);

    let mut last_report = Instant::now() - report_every;
    let mut last_poll = Instant::now();

    while RUNNING.load(Ordering::SeqCst) {
        let now = Instant::now();
        let mut did_report = false;

        if now.duration_since(last_report) >= report_every {
            last_report = now;
            last_poll = now;
            did_report = true;

            let snap = collector.collect();
            match client.send_report(&host_info, &snap) {
                Ok(queries) => {
                    if !queries.is_empty() {
                        process_queries(&cfg, &client, queries);
                    }
                }
                Err(err) => {
                    eprintln!("[agent] report failed: {}", err);
                }
            }

            if cfg.once {
                break;
            }
        }

        if !did_report && cfg.poll_interval_secs > 0 && now.duration_since(last_poll) >= poll_every
        {
            last_poll = now;
            match client.poll_queries(&cfg.host_id) {
                Ok(queries) => {
                    if !queries.is_empty() {
                        process_queries(&cfg, &client, queries);
                    }
                }
                Err(err) => {
                    eprintln!("[agent] poll failed: {}", err);
                }
            }
        }

        thread::sleep(Duration::from_secs(1));
    }

    eprintln!("[agent] shutting down cleanly");
}
