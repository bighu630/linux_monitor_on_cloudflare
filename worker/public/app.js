(() => {
  const TOKEN_KEY = 'linux_monitor_dashboard_token';
  const THEME_KEY = 'linux_monitor_theme';

  const state = {
    token: localStorage.getItem(TOKEN_KEY) || '',
    authRequired: false,
    hosts: [],
    selectedHostId: null,
    range: '6h',
    tab: 'overview',
    autoRefresh: true,
    refreshTimer: null,
    metricsPoints: [],
    tableMode: { cpu: false, mem: false, load: false, net: false },
    processesData: { ts: 0, top_cpu: [], top_mem: [] },
    procsMode: 'cpu',
    procsSearch: '',
    logQueries: [],
    activeLogQueryId: null,
    logPollTimer: null,
  };

  const $ = (id) => document.getElementById(id);

  // ---------------- Theme ----------------
  function applyTheme(theme) {
    const root = document.documentElement;
    if (theme === 'dark' || theme === 'light') {
      root.setAttribute('data-theme', theme);
      localStorage.setItem(THEME_KEY, theme);
    } else {
      root.removeAttribute('data-theme');
      localStorage.removeItem(THEME_KEY);
    }
    const label = theme === 'dark' ? '深色' : theme === 'light' ? '浅色' : '自动';
    $('btn-theme').textContent = `主题: ${label}`;
  }

  function initTheme() {
    applyTheme(localStorage.getItem(THEME_KEY) || 'auto');
    $('btn-theme').addEventListener('click', () => {
      const cur = localStorage.getItem(THEME_KEY) || 'auto';
      const next = cur === 'auto' ? 'dark' : cur === 'dark' ? 'light' : 'auto';
      applyTheme(next);
      renderCharts();
    });
  }

  // ---------------- Formatting ----------------
  function formatBytes(bytes) {
    const n = Number(bytes) || 0;
    if (n < 1024) return `${n.toFixed(0)} B`;
    const units = ['KB', 'MB', 'GB', 'TB', 'PB'];
    let val = n;
    let idx = -1;
    while (val >= 1024 && idx < units.length - 1) {
      val /= 1024;
      idx++;
    }
    return `${val >= 100 ? val.toFixed(0) : val.toFixed(1)} ${units[idx]}`;
  }

  function formatRate(bps) {
    return `${formatBytes(bps)}/s`;
  }

  function formatUptime(secs) {
    const s = Math.max(0, Math.floor(Number(secs) || 0));
    const days = Math.floor(s / 86400);
    const hours = Math.floor((s % 86400) / 3600);
    const mins = Math.floor((s % 3600) / 60);
    if (days > 0) return `${days}d ${hours}h`;
    if (hours > 0) return `${hours}h ${mins}m`;
    return `${mins}m`;
  }

  function formatTime(ts, includeDate = false) {
    const d = new Date(ts * 1000);
    const pad = (n) => String(n).padStart(2, '0');
    const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
    if (!includeDate) return hm;
    return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${hm}`;
  }

  function formatFullTime(ts) {
    const d = new Date(ts * 1000);
    const pad = (n) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
  }

  function formatAgo(ts) {
    const diff = Math.max(0, Math.floor(Date.now() / 1000) - ts);
    if (diff < 60) return `${diff} 秒前`;
    if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
    if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
    return `${Math.floor(diff / 86400)} 天前`;
  }

  function escapeHtml(str) {
    return String(str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  // ---------------- API Client ----------------
  async function apiFetch(path, options = {}) {
    const headers = new Headers(options.headers || {});
    if (state.token) {
      headers.set('Authorization', `Bearer ${state.token}`);
    }
    if (options.body && !headers.has('Content-Type')) {
      headers.set('Content-Type', 'application/json');
    }

    const res = await fetch(path, { ...options, headers });
    if (res.status === 401) {
      showAuthModal();
      throw new Error('Unauthorized');
    }
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      throw new Error(data.error || `HTTP ${res.status}`);
    }
    return data;
  }

  function showAuthModal(msg = '') {
    $('auth-modal').classList.remove('hidden');
    const errEl = $('auth-error');
    if (msg) {
      errEl.textContent = msg;
      errEl.classList.remove('hidden');
    } else {
      errEl.classList.add('hidden');
    }
    $('auth-token-input').focus();
  }

  function hideAuthModal() {
    $('auth-modal').classList.add('hidden');
  }

  // ---------------- Hosts & Overview ----------------
  async function loadHosts() {
    const data = await apiFetch('/api/hosts');
    state.hosts = data.hosts || [];
    const onlineCount = state.hosts.filter((h) => h.online).length;
    $('host-count').textContent = `${onlineCount} / ${state.hosts.length} 在线`;

    if (state.hosts.length === 0) {
      state.selectedHostId = null;
      $('host-list').innerHTML = '<div class="empty-hint">暂无已注册主机</div>';
      $('empty-state').classList.remove('hidden');
      $('host-detail').classList.add('hidden');
      return;
    }

    $('empty-state').classList.add('hidden');
    $('host-detail').classList.remove('hidden');

    if (!state.selectedHostId || !state.hosts.some((h) => h.id === state.selectedHostId)) {
      state.selectedHostId = state.hosts[0].id;
    }

    renderHostList();
    renderHostHeaderAndKpis();
    await loadSelectedHostData();
  }

  function renderHostList() {
    const container = $('host-list');
    container.innerHTML = state.hosts
      .map((h) => {
        const active = h.id === state.selectedHostId ? 'active' : '';
        const latest = h.latest;
        const cpu = latest ? `${latest.cpu_percent.toFixed(1)}%` : '—';
        const memPct =
          latest && latest.mem_total_bytes > 0
            ? `${((latest.mem_used_bytes / latest.mem_total_bytes) * 100).toFixed(0)}%`
            : '—';
        const diskPct =
          latest && latest.disk_total_bytes > 0
            ? `${((latest.disk_used_bytes / latest.disk_total_bytes) * 100).toFixed(0)}%`
            : '—';
        const statusCls = h.online ? 'online' : 'offline';
        const statusText = h.online ? '在线' : '离线';
        return `
          <button type="button" class="host-item ${active}" data-host-id="${escapeHtml(h.id)}">
            <div class="host-item-top">
              <span class="host-item-name">${escapeHtml(h.name)}</span>
              <span class="status-badge ${statusCls}"><span class="dot"></span>${statusText}</span>
            </div>
            <div class="host-item-meta">${escapeHtml(h.os || h.arch || h.id)} ${h.ip_address ? `· ${escapeHtml(h.ip_address)}` : ''}</div>
            <div class="host-item-stats">
              <div><span>CPU</span>${cpu}</div>
              <div><span>内存</span>${memPct}</div>
              <div><span>磁盘</span>${diskPct}</div>
            </div>
          </button>`;
      })
      .join('');

    container.querySelectorAll('.host-item').forEach((btn) => {
      btn.addEventListener('click', () => {
        const id = btn.getAttribute('data-host-id');
        if (id && id !== state.selectedHostId) {
          state.selectedHostId = id;
          state.activeLogQueryId = null;
          renderHostList();
          renderHostHeaderAndKpis();
          loadSelectedHostData();
        }
      });
    });
  }

  function getSelectedHost() {
    return state.hosts.find((h) => h.id === state.selectedHostId) || null;
  }

  function renderHostHeaderAndKpis() {
    const h = getSelectedHost();
    if (!h) return;

    $('detail-name').textContent = h.name;
    const statusEl = $('detail-status');
    statusEl.className = `status-badge ${h.online ? 'online' : 'offline'}`;
    statusEl.innerHTML = `<span class="dot"></span>${h.online ? '在线' : '离线'}`;

    const metaParts = [
      `ID: ${h.id}`,
      h.os && `系统: ${h.os}`,
      h.kernel && `内核: ${h.kernel}`,
      h.arch && `架构: ${h.arch} (${h.cpu_cores}C)`,
      h.ip_address && `IP: ${h.ip_address}`,
      `最近上报: ${formatAgo(h.last_seen_at)}`,
    ].filter(Boolean);
    $('detail-meta').innerHTML = metaParts.map((m) => `<span>${escapeHtml(m)}</span>`).join('');

    const m = h.latest;
    if (!m) {
      ['cpu', 'mem', 'disk', 'load', 'net', 'uptime'].forEach((k) => {
        $(`kpi-${k}`).textContent = '—';
        $(`kpi-${k}-sub`).textContent = '暂无采样数据';
      });
      $('disk-list').innerHTML = '<div class="empty-hint">暂无磁盘信息</div>';
      return;
    }

    $('kpi-cpu').textContent = `${m.cpu_percent.toFixed(1)}%`;
    $('kpi-cpu-sub').textContent = `${h.cpu_cores} 核 · 进程 ${m.procs_running}/${m.procs_total}`;

    const memPct = m.mem_total_bytes > 0 ? (m.mem_used_bytes / m.mem_total_bytes) * 100 : 0;
    $('kpi-mem').textContent = `${memPct.toFixed(1)}%`;
    $('kpi-mem-sub').textContent = `${formatBytes(m.mem_used_bytes)} / ${formatBytes(m.mem_total_bytes)}`;

    const diskPct = m.disk_total_bytes > 0 ? (m.disk_used_bytes / m.disk_total_bytes) * 100 : 0;
    $('kpi-disk').textContent = `${diskPct.toFixed(1)}%`;
    $('kpi-disk-sub').textContent = `${formatBytes(m.disk_used_bytes)} / ${formatBytes(m.disk_total_bytes)}`;

    $('kpi-load').textContent = m.load_1.toFixed(2);
    $('kpi-load-sub').textContent = `5m: ${m.load_5.toFixed(2)} · 15m: ${m.load_15.toFixed(2)}`;

    $('kpi-net').textContent = `↓ ${formatRate(m.net_rx_bps)}`;
    $('kpi-net-sub').textContent = `↑ ${formatRate(m.net_tx_bps)} · 累计 ↓${formatBytes(m.net_rx_total)}`;

    $('kpi-uptime').textContent = formatUptime(m.uptime_secs);
    $('kpi-uptime-sub').textContent = h.agent_version ? `Agent v${h.agent_version}` : 'Agent 运行中';

    renderDisks(m.disks || []);
  }

  function renderDisks(disks) {
    const list = $('disk-list');
    $('disk-summary-meta').textContent = `共 ${disks.length} 个挂载点`;
    if (!disks.length) {
      list.innerHTML = '<div class="empty-hint">暂无挂载点信息</div>';
      return;
    }
    list.innerHTML = disks
      .map((d) => {
        const pct = Math.min(100, Math.max(0, Number(d.percent) || 0));
        const cls = pct >= 90 ? 'crit' : pct >= 80 ? 'warn' : '';
        return `
          <div class="disk-row">
            <div class="disk-mount" title="${escapeHtml(d.mount)}">
              ${escapeHtml(d.mount)}<span class="disk-fs">${escapeHtml(d.fs_type || '')}</span>
            </div>
            <div class="disk-bar-track">
              <div class="disk-bar-fill ${cls}" style="width: ${pct.toFixed(1)}%"></div>
            </div>
            <div class="disk-nums">
              ${formatBytes(d.used_bytes)} / ${formatBytes(d.total_bytes)}
              <strong>${pct.toFixed(1)}%</strong>
            </div>
          </div>`;
      })
      .join('');
  }

  async function loadSelectedHostData() {
    if (!state.selectedHostId) return;
    if (state.tab === 'overview') {
      const res = await apiFetch(
        `/api/hosts/${encodeURIComponent(state.selectedHostId)}/metrics?range=${encodeURIComponent(state.range)}`,
      );
      state.metricsPoints = res.points || [];
      renderCharts();
    } else if (state.tab === 'processes') {
      await loadProcesses();
    } else {
      await loadLogHistory();
    }
  }

  // ---------------- Interactive Single-Axis SVG Charts ----------------
  function getCssVar(name) {
    return getComputedStyle(document.body).getPropertyValue(name).trim();
  }

  const CHART_DEFS = {
    cpu: {
      container: 'chart-cpu',
      fixedMax: 100,
      formatVal: (v) => `${v.toFixed(1)}%`,
      area: true,
      series: [{ key: 'cpu_percent', label: 'CPU', colorVar: '--series-1' }],
    },
    mem: {
      container: 'chart-mem',
      legend: 'legend-mem',
      fixedMax: 100,
      formatVal: (v) => `${v.toFixed(1)}%`,
      series: [
        { key: 'mem_percent', label: '内存', colorVar: '--series-1' },
        { key: 'swap_percent', label: 'Swap', colorVar: '--series-2' },
      ],
    },
    load: {
      container: 'chart-load',
      legend: 'legend-load',
      fixedMax: null,
      formatVal: (v) => v.toFixed(2),
      series: [
        { key: 'load_1', label: '1m', colorVar: '--series-1' },
        { key: 'load_5', label: '5m', colorVar: '--series-2' },
        { key: 'load_15', label: '15m', colorVar: '--series-3' },
      ],
    },
    net: {
      container: 'chart-net',
      legend: 'legend-net',
      fixedMax: null,
      formatVal: (v) => formatRate(v),
      series: [
        { key: 'net_rx_bps', label: '入站 RX', colorVar: '--series-1' },
        { key: 'net_tx_bps', label: '出站 TX', colorVar: '--series-2' },
      ],
    },
  };

  function renderCharts() {
    for (const [id, def] of Object.entries(CHART_DEFS)) {
      if (def.legend) {
        $(def.legend).innerHTML = def.series
          .map(
            (s) =>
              `<span class="legend-item"><span class="legend-swatch" style="background:var(${s.colorVar})"></span>${escapeHtml(s.label)}</span>`,
          )
          .join('');
      }
      if (state.tableMode[id]) {
        renderChartTable(def, state.metricsPoints);
      } else {
        renderLineChart(def, state.metricsPoints);
      }
    }
  }

  function renderChartTable(def, points) {
    const el = $(def.container);
    if (!points.length) {
      el.innerHTML = '<div class="empty-hint">该时间范围暂无历史数据</div>';
      return;
    }
    const recent = [...points].reverse().slice(0, 120);
    const headers = ['时间', ...def.series.map((s) => s.label)]
      .map((h) => `<th>${escapeHtml(h)}</th>`)
      .join('');
    const rows = recent
      .map((pt) => {
        const cols = def.series
          .map((s) => `<td>${escapeHtml(def.formatVal(Number(pt[s.key]) || 0))}</td>`)
          .join('');
        return `<tr><td>${escapeHtml(formatFullTime(pt.ts))}</td>${cols}</tr>`;
      })
      .join('');
    el.innerHTML = `<div class="data-table-wrap"><table class="data-table"><thead><tr>${headers}</tr></thead><tbody>${rows}</tbody></table></div>`;
  }

  function renderLineChart(def, points) {
    const el = $(def.container);
    if (!points.length) {
      el.innerHTML = '<div class="empty-hint">该时间范围暂无历史数据</div>';
      return;
    }

    const width = Math.max(360, el.clientWidth || 520);
    const height = 210;
    const pad = { top: 12, right: 14, bottom: 26, left: 54 };
    const plotW = width - pad.left - pad.right;
    const plotH = height - pad.top - pad.bottom;

    let maxVal = def.fixedMax;
    if (maxVal === null) {
      let peak = 0;
      for (const pt of points) {
        for (const s of def.series) {
          const v = Number(pt[s.key]) || 0;
          if (v > peak) peak = v;
        }
      }
      maxVal = peak <= 0 ? 1 : peak * 1.15;
    }

    const minTs = points[0].ts;
    const maxTs = points.length > 1 ? points[points.length - 1].ts : minTs + 60;
    const tsSpan = Math.max(1, maxTs - minTs);

    const xOf = (ts) =>
      points.length === 1
        ? pad.left + plotW / 2
        : pad.left + ((ts - minTs) / tsSpan) * plotW;
    const yOf = (val) => pad.top + plotH - (Math.min(maxVal, Math.max(0, val)) / maxVal) * plotH;

    // Gridlines (4 horizontal steps)
    const ticks = 4;
    let gridSvg = '';
    for (let i = 0; i <= ticks; i++) {
      const ratio = i / ticks;
      const y = pad.top + plotH * (1 - ratio);
      const val = maxVal * ratio;
      const lineCls = i === 0 ? 'chart-baseline' : 'chart-gridline';
      gridSvg += `<line x1="${pad.left}" y1="${y.toFixed(1)}" x2="${width - pad.right}" y2="${y.toFixed(1)}" class="${lineCls}" />`;
      gridSvg += `<text x="${pad.left - 8}" y="${(y + 3.5).toFixed(1)}" text-anchor="end" class="chart-axis-text">${escapeHtml(def.formatVal(val))}</text>`;
    }

    // X-axis labels
    const includeDate = state.range === '7d' || state.range === '30d';
    const xTickCount = 4;
    let xAxisSvg = '';
    for (let i = 0; i <= xTickCount; i++) {
      const ts = minTs + Math.round((tsSpan * i) / xTickCount);
      const x = pad.left + (plotW * i) / xTickCount;
      const anchor = i === 0 ? 'start' : i === xTickCount ? 'end' : 'middle';
      xAxisSvg += `<text x="${x.toFixed(1)}" y="${height - 6}" text-anchor="${anchor}" class="chart-axis-text">${escapeHtml(formatTime(ts, includeDate))}</text>`;
    }

    // Series paths (2px crisp strokes)
    let pathsSvg = '';
    def.series.forEach((s) => {
      const color = getCssVar(s.colorVar);
      const coords = points.map((pt) => [xOf(pt.ts), yOf(Number(pt[s.key]) || 0)]);
      if (coords.length === 1) {
        pathsSvg += `<circle cx="${coords[0][0].toFixed(1)}" cy="${coords[0][1].toFixed(1)}" r="4" fill="${color}" stroke="var(--surface-1)" stroke-width="2" />`;
      } else {
        const d = coords
          .map((c, idx) => `${idx === 0 ? 'M' : 'L'}${c[0].toFixed(1)},${c[1].toFixed(1)}`)
          .join(' ');
        if (def.area) {
          const areaD = `${d} L${coords[coords.length - 1][0].toFixed(1)},${(pad.top + plotH).toFixed(1)} L${coords[0][0].toFixed(1)},${(pad.top + plotH).toFixed(1)} Z`;
          pathsSvg += `<path d="${areaD}" fill="${color}" fill-opacity="0.12" />`;
        }
        pathsSvg += `<path d="${d}" fill="none" stroke="${color}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" />`;
      }
    });

    el.innerHTML = `
      <svg class="chart-svg" viewBox="0 0 ${width} ${height}" preserveAspectRatio="none">
        ${gridSvg}
        ${xAxisSvg}
        ${pathsSvg}
        <g class="hover-layer hidden">
          <line class="chart-crosshair" y1="${pad.top}" y2="${pad.top + plotH}" x1="0" x2="0" />
          ${def.series
            .map(
              (s, i) =>
                `<circle class="hover-dot" data-idx="${i}" r="4.5" fill="var(${s.colorVar})" stroke="var(--surface-1)" stroke-width="2" cx="0" cy="0" />`,
            )
            .join('')}
        </g>
        <rect class="hit-area" x="${pad.left}" y="${pad.top}" width="${plotW}" height="${plotH}" fill="transparent" />
      </svg>`;

    const svg = el.querySelector('svg');
    const hit = svg.querySelector('.hit-area');
    const hoverLayer = svg.querySelector('.hover-layer');
    const crosshair = svg.querySelector('.chart-crosshair');
    const dots = svg.querySelectorAll('.hover-dot');
    const tooltip = $('chart-tooltip');

    function handlePointer(clientX, clientY) {
      const rect = svg.getBoundingClientRect();
      const relX = ((clientX - rect.left) / rect.width) * width;
      const clampedX = Math.min(pad.left + plotW, Math.max(pad.left, relX));
      const targetTs = minTs + ((clampedX - pad.left) / plotW) * tsSpan;

      // Nearest point by timestamp
      let bestIdx = 0;
      let bestDist = Infinity;
      for (let i = 0; i < points.length; i++) {
        const dist = Math.abs(points[i].ts - targetTs);
        if (dist < bestDist) {
          bestDist = dist;
          bestIdx = i;
        }
      }

      const pt = points[bestIdx];
      const px = xOf(pt.ts);
      crosshair.setAttribute('x1', px.toFixed(1));
      crosshair.setAttribute('x2', px.toFixed(1));

      const rowsHtml = def.series
        .map((s, idx) => {
          const val = Number(pt[s.key]) || 0;
          const py = yOf(val);
          dots[idx].setAttribute('cx', px.toFixed(1));
          dots[idx].setAttribute('cy', py.toFixed(1));
          return `
            <div class="tooltip-row">
              <span class="tooltip-label">
                <span class="legend-swatch" style="background:var(${s.colorVar})"></span>
                ${escapeHtml(s.label)}
              </span>
              <span class="tooltip-val">${escapeHtml(def.formatVal(val))}</span>
            </div>`;
        })
        .join('');

      hoverLayer.classList.remove('hidden');
      tooltip.innerHTML = `<div class="tooltip-time">${escapeHtml(formatFullTime(pt.ts))}</div>${rowsHtml}`;
      tooltip.classList.remove('hidden');

      const tw = tooltip.offsetWidth || 170;
      const th = tooltip.offsetHeight || 80;
      const left = clientX + 14 + tw > window.innerWidth ? clientX - tw - 14 : clientX + 14;
      const top = Math.max(8, Math.min(window.innerHeight - th - 8, clientY - th / 2));
      tooltip.style.left = `${left}px`;
      tooltip.style.top = `${top}px`;
    }

    hit.addEventListener('mousemove', (e) => handlePointer(e.clientX, e.clientY));
    hit.addEventListener(
      'touchmove',
      (e) => {
        if (e.touches[0]) handlePointer(e.touches[0].clientX, e.touches[0].clientY);
      },
      { passive: true },
    );
    const hideHover = () => {
      hoverLayer.classList.add('hidden');
      tooltip.classList.add('hidden');
    };
    hit.addEventListener('mouseleave', hideHover);
    hit.addEventListener('touchend', hideHover);
  }

  // ---------------- Top 50 Processes ----------------
  async function loadProcesses() {
    if (!state.selectedHostId) return;
    const data = await apiFetch(
      `/api/hosts/${encodeURIComponent(state.selectedHostId)}/processes`,
    );
    state.processesData = {
      ts: Number(data.ts) || 0,
      top_cpu: Array.isArray(data.top_cpu) ? data.top_cpu : [],
      top_mem: Array.isArray(data.top_mem) ? data.top_mem : [],
    };
    renderProcesses();
  }

  function renderProcesses() {
    const tbody = $('procs-tbody');
    const list = state.procsMode === 'mem' ? state.processesData.top_mem : state.processesData.top_cpu;
    const ts = state.processesData.ts;
    const q = state.procsSearch.trim().toLowerCase();

    const filtered = q
      ? list.filter((p) => {
          return (
            String(p.pid).includes(q) ||
            (p.user || '').toLowerCase().includes(q) ||
            (p.name || '').toLowerCase().includes(q) ||
            (p.cmdline || '').toLowerCase().includes(q)
          );
        })
      : list;

    const modeLabel = state.procsMode === 'mem' ? '内存 (RSS)' : 'CPU';
    $('procs-meta').textContent = ts
      ? `按 ${modeLabel} 降序 Top ${list.length} · 采样时间 ${formatFullTime(ts)}${q ? ` · 匹配 ${filtered.length} 条` : ''}`
      : '暂无进程快照（请确认节点运行支持 Top 50 进程的 Agent 版本）';

    if (!filtered.length) {
      tbody.innerHTML = `<tr><td colspan="8" class="empty-hint">${list.length ? '无匹配的进程' : '暂无进程数据'}</td></tr>`;
      return;
    }

    const maxCpu = Math.max(100, ...filtered.map((p) => Number(p.cpu_percent) || 0));
    const maxMemPct = Math.max(1, ...filtered.map((p) => Number(p.mem_percent) || 0));

    tbody.innerHTML = filtered
      .map((p, idx) => {
        const cpu = Number(p.cpu_percent) || 0;
        const memPct = Number(p.mem_percent) || 0;
        const cpuBarW = Math.min(100, (cpu / maxCpu) * 100);
        const memBarW = Math.min(100, (memPct / maxMemPct) * 100);
        return `
          <tr>
            <td class="col-rank">${idx + 1}</td>
            <td class="col-pid">${p.pid}</td>
            <td class="col-user">${escapeHtml(p.user || '—')}</td>
            <td class="col-name" title="${escapeHtml(p.name)}">${escapeHtml(p.name)}</td>
            <td class="col-state">${escapeHtml(p.state || '—')}</td>
            <td class="col-cpu">
              <span class="proc-bar-cell">
                <span>${cpu.toFixed(1)}%</span>
                <span class="proc-bar-track"><span class="proc-bar-fill cpu" style="width:${cpuBarW.toFixed(1)}%"></span></span>
              </span>
            </td>
            <td class="col-mem">
              <span class="proc-bar-cell">
                <span>${formatBytes(p.mem_bytes)} (${memPct.toFixed(1)}%)</span>
                <span class="proc-bar-track"><span class="proc-bar-fill mem" style="width:${memBarW.toFixed(1)}%"></span></span>
              </span>
            </td>
            <td class="col-cmd" title="${escapeHtml(p.cmdline || p.name)}">${escapeHtml(p.cmdline || p.name)}</td>
          </tr>`;
      })
      .join('');
  }

  // ---------------- Log Querying ----------------
  function syncLogFormFields() {
    const src = $('log-source').value;
    $('field-unit').classList.toggle('hidden', src !== 'journalctl');
    $('field-since').classList.toggle('hidden', src !== 'journalctl');
    $('field-level').classList.toggle('hidden', src === 'file');
    $('field-path').classList.toggle('hidden', src !== 'file');
  }

  function describeQuery(q) {
    const p = q.params || {};
    const parts = [];
    if (q.source === 'journalctl' && p.unit) parts.push(`unit=${p.unit}`);
    if (q.source === 'file' && p.path) parts.push(p.path);
    if (p.since) parts.push(p.since);
    if (p.level) parts.push(`level>=${p.level}`);
    if (p.grep) parts.push(`grep="${p.grep}"`);
    parts.push(`tail ${p.lines || 100}`);
    return parts.join(' · ');
  }

  function statusLabel(st) {
    const map = {
      pending: '排队中',
      running: '执行中',
      completed: '已完成',
      failed: '失败',
      timeout: '超时',
    };
    return map[st] || st;
  }

  function statusBadgeClass(st) {
    if (st === 'completed') return 'online';
    if (st === 'failed' || st === 'timeout') return 'offline';
    return 'pending';
  }

  async function loadLogHistory() {
    if (!state.selectedHostId) return;
    const data = await apiFetch(
      `/api/hosts/${encodeURIComponent(state.selectedHostId)}/logs?limit=25`,
    );
    state.logQueries = data.queries || [];
    if (!state.activeLogQueryId && state.logQueries.length > 0) {
      state.activeLogQueryId = state.logQueries[0].id;
    }
    renderLogHistory();
    renderActiveLogViewer();
  }

  function renderLogHistory() {
    const list = $('log-history-list');
    if (!state.logQueries.length) {
      list.innerHTML = '<div class="empty-hint">暂无日志查询记录</div>';
      return;
    }
    list.innerHTML = state.logQueries
      .map((q) => {
        const active = q.id === state.activeLogQueryId ? 'active' : '';
        return `
          <button type="button" class="log-history-item ${active}" data-qid="${escapeHtml(q.id)}">
            <div class="log-history-top">
              <span>${escapeHtml(q.source)}</span>
              <span class="status-badge ${statusBadgeClass(q.status)}"><span class="dot"></span>${statusLabel(q.status)}</span>
            </div>
            <div class="log-history-desc">${escapeHtml(describeQuery(q))}</div>
            <div class="log-history-desc">${escapeHtml(formatFullTime(q.created_at))}</div>
          </button>`;
      })
      .join('');

    list.querySelectorAll('.log-history-item').forEach((btn) => {
      btn.addEventListener('click', () => {
        state.activeLogQueryId = btn.getAttribute('data-qid');
        renderLogHistory();
        renderActiveLogViewer();
      });
    });
  }

  function renderActiveLogViewer() {
    const q = state.logQueries.find((x) => x.id === state.activeLogQueryId);
    if (!q) {
      $('log-viewer-title').textContent = '查询输出';
      $('log-viewer-meta').textContent = '选择左侧记录或发起新查询';
      $('log-output').textContent = '等待查询...';
      return;
    }
    $('log-viewer-title').textContent = `${q.source} · ${statusLabel(q.status)}`;
    $('log-viewer-meta').textContent = `${describeQuery(q)} · ${formatFullTime(q.updated_at)}${q.truncated ? ' · 输出已截断至最新内容' : ''}`;

    if (q.status === 'pending' || q.status === 'running') {
      $('log-output').textContent = '正在等待 Linux Agent 拉取并执行日志查询（通常 1~10 秒）...';
    } else if (q.error) {
      $('log-output').textContent = `[错误] ${q.error}`;
    } else {
      $('log-output').textContent = q.output || '(无匹配日志输出)';
    }
  }

  function pollLogQueryUntilDone(queryId) {
    if (state.logPollTimer) clearInterval(state.logPollTimer);
    let attempts = 0;
    state.logPollTimer = setInterval(async () => {
      attempts++;
      if (attempts > 40) {
        clearInterval(state.logPollTimer);
        state.logPollTimer = null;
        $('log-form-status').textContent = '等待超时，请确认节点在线并稍后刷新历史记录。';
        return;
      }
      try {
        const res = await apiFetch(`/api/logs/${encodeURIComponent(queryId)}`);
        const q = res.query;
        const idx = state.logQueries.findIndex((x) => x.id === q.id);
        if (idx >= 0) state.logQueries[idx] = q;
        else state.logQueries.unshift(q);
        renderLogHistory();
        if (state.activeLogQueryId === q.id) renderActiveLogViewer();

        if (q.status === 'completed' || q.status === 'failed' || q.status === 'timeout') {
          clearInterval(state.logPollTimer);
          state.logPollTimer = null;
          $('log-form-status').textContent =
            q.status === 'completed' ? '查询完成' : `查询状态：${statusLabel(q.status)}`;
        }
      } catch {
        // Ignore transient poll errors
      }
    }, 1500);
  }

  // ---------------- Event Wiring ----------------
  function setupEvents() {
    // Time range selector
    $('range-selector').querySelectorAll('button').forEach((btn) => {
      btn.addEventListener('click', () => {
        $('range-selector').querySelectorAll('button').forEach((b) => b.classList.remove('active'));
        btn.classList.add('active');
        state.range = btn.getAttribute('data-range') || '6h';
        loadSelectedHostData();
      });
    });

    // Tabs
    document.querySelectorAll('.tab').forEach((tabBtn) => {
      tabBtn.addEventListener('click', () => {
        const target = tabBtn.getAttribute('data-tab');
        state.tab = target;
        document.querySelectorAll('.tab').forEach((b) => {
          const active = b.getAttribute('data-tab') === target;
          b.classList.toggle('active', active);
          b.setAttribute('aria-selected', String(active));
        });
        $('tab-overview').classList.toggle('hidden', target !== 'overview');
        $('tab-processes').classList.toggle('hidden', target !== 'processes');
        $('tab-logs').classList.toggle('hidden', target !== 'logs');
        loadSelectedHostData();
      });
    });

    // Chart / Table view toggles
    document.querySelectorAll('.view-toggle').forEach((btn) => {
      btn.addEventListener('click', () => {
        const target = btn.getAttribute('data-target');
        state.tableMode[target] = !state.tableMode[target];
        btn.textContent = state.tableMode[target] ? '图表' : '表格';
        btn.classList.toggle('active', state.tableMode[target]);
        renderCharts();
      });
    });

    // Auto-refresh & manual refresh
    $('btn-autorefresh').addEventListener('click', () => {
      state.autoRefresh = !state.autoRefresh;
      $('btn-autorefresh').setAttribute('aria-pressed', String(state.autoRefresh));
      $('autorefresh-dot').classList.toggle('paused', !state.autoRefresh);
      setupRefreshTimer();
    });

    $('btn-refresh').addEventListener('click', () => loadHosts().catch(() => {}));

    // Delete host
    $('btn-delete-host').addEventListener('click', async () => {
      const h = getSelectedHost();
      if (!h) return;
      if (!confirm(`确定删除节点 "${h.name}" 及其所有历史监控指标和日志查询记录吗？`)) return;
      await apiFetch(`/api/hosts/${encodeURIComponent(h.id)}`, { method: 'DELETE' });
      state.selectedHostId = null;
      await loadHosts();
    });

    // Top 50 Processes mode & search
    $('procs-mode').querySelectorAll('button').forEach((btn) => {
      btn.addEventListener('click', () => {
        $('procs-mode').querySelectorAll('button').forEach((b) => b.classList.remove('active'));
        btn.classList.add('active');
        state.procsMode = btn.getAttribute('data-mode') || 'cpu';
        renderProcesses();
      });
    });

    $('procs-search').addEventListener('input', (e) => {
      state.procsSearch = e.target.value || '';
      renderProcesses();
    });

    // Log query form
    $('log-source').addEventListener('change', syncLogFormFields);
    syncLogFormFields();

    $('log-form').addEventListener('submit', async (e) => {
      e.preventDefault();
      if (!state.selectedHostId) return;
      const btn = $('btn-run-log');
      btn.disabled = true;
      $('log-form-status').textContent = '正在提交查询...';

      const source = $('log-source').value;
      const params = {
        lines: parseInt($('log-lines').value, 10) || 100,
        grep: $('log-grep').value.trim() || undefined,
      };
      if (source === 'journalctl') {
        params.unit = $('log-unit').value.trim() || undefined;
        params.since = $('log-since').value || undefined;
        params.level = $('log-level').value || undefined;
      } else if (source === 'dmesg') {
        params.level = $('log-level').value || undefined;
      } else if (source === 'file') {
        params.path = $('log-path').value.trim();
      }

      try {
        const res = await apiFetch(
          `/api/hosts/${encodeURIComponent(state.selectedHostId)}/logs`,
          {
            method: 'POST',
            body: JSON.stringify({ source, params }),
          },
        );
        const q = res.query;
        state.logQueries.unshift(q);
        state.activeLogQueryId = q.id;
        renderLogHistory();
        renderActiveLogViewer();
        $('log-form-status').textContent = '已下发，等待 Agent 回传结果...';
        pollLogQueryUntilDone(q.id);
      } catch (err) {
        $('log-form-status').textContent = `提交失败: ${err.message}`;
      } finally {
        btn.disabled = false;
      }
    });

    $('btn-reload-logs').addEventListener('click', () => loadLogHistory().catch(() => {}));

    $('btn-copy-log').addEventListener('click', async () => {
      const text = $('log-output').textContent || '';
      try {
        await navigator.clipboard.writeText(text);
        $('btn-copy-log').textContent = '已复制';
        setTimeout(() => ($('btn-copy-log').textContent = '复制'), 1200);
      } catch {
        // Fallback ignored
      }
    });

    $('btn-download-log').addEventListener('click', () => {
      const q = state.logQueries.find((x) => x.id === state.activeLogQueryId);
      if (!q) return;
      const blob = new Blob([q.output || q.error || ''], { type: 'text/plain;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `${q.host_id}-${q.source}-${q.created_at}.log`;
      a.click();
      URL.revokeObjectURL(url);
    });

    // Auth modal
    $('auth-form').addEventListener('submit', async (e) => {
      e.preventDefault();
      const token = $('auth-token-input').value.trim();
      if (!token) return;
      state.token = token;
      const status = await fetch('/api/auth/status', {
        headers: { Authorization: `Bearer ${token}` },
      }).then((r) => r.json());
      if (status.authenticated) {
        localStorage.setItem(TOKEN_KEY, token);
        $('btn-logout').classList.remove('hidden');
        hideAuthModal();
        loadHosts().catch(() => {});
      } else {
        state.token = '';
        showAuthModal('令牌不正确，请重试。');
      }
    });

    $('btn-logout').addEventListener('click', () => {
      state.token = '';
      localStorage.removeItem(TOKEN_KEY);
      $('btn-logout').classList.add('hidden');
      showAuthModal();
    });

    // Redraw SVG charts on window resize
    let resizeTimer = null;
    window.addEventListener('resize', () => {
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => {
        if (state.tab === 'overview') renderCharts();
      }, 150);
    });
  }

  function setupRefreshTimer() {
    if (state.refreshTimer) clearInterval(state.refreshTimer);
    if (state.autoRefresh) {
      state.refreshTimer = setInterval(() => {
        if (!document.hidden) loadHosts().catch(() => {});
      }, 30000);
    }
  }

  async function bootstrap() {
    initTheme();
    setupEvents();
    setupRefreshTimer();

    try {
      const headers = state.token ? { Authorization: `Bearer ${state.token}` } : {};
      const status = await fetch('/api/auth/status', { headers }).then((r) => r.json());
      state.authRequired = Boolean(status.authRequired);
      if (state.authRequired && !status.authenticated) {
        showAuthModal();
        return;
      }
      if (state.authRequired && status.authenticated) {
        $('btn-logout').classList.remove('hidden');
      }
      await loadHosts();
    } catch (err) {
      console.error('Bootstrap failed:', err);
    }
  }

  bootstrap();
})();
