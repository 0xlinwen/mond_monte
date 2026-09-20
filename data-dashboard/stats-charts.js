/* Hourly UTC spread charts. Missing buckets remain gaps, not zeroes. */
function renderSpreadCharts(container, rows, start, end) {
  container.replaceChildren();
  if (!rows.length) return;
  const hourMs = 3600000;
  const startMs = Date.parse(`${start}T00:00:00Z`);
  const hours = Math.round((Date.parse(`${end}T00:00:00Z`) - startMs) / hourMs) + 24;
  const buckets = new Map(rows.map(row => [Math.round((Date.parse(`${row.date}T00:00:00Z`) - startMs) / hourMs) + row.hour, row]));
  const thresholds = [100, 1000, 10000, 100000];
  const labels = ['$100', '$1k', '$10k', '$100k'];
  const colors = ['#2563eb', '#0d9488', '#b45309', '#9333ea'];
  const step = hours <= 24 ? 3 : hours <= 48 ? 6 : hours <= 96 ? 12 : 24;
  const width = Math.max(1000, Math.ceil(hours / step) * 60 + 66), height = 300, left = 48, right = 18, top = 16, bottom = 54;
  const plotWidth = width - left - right, plotHeight = height - top - bottom;
  const x = hour => left + hour / (hours - 1) * plotWidth;
  const y = value => top + (100 - value) / 100 * plotHeight;
  const stamp = hour => new Date(startMs + hour * hourMs).toISOString();
  const fmt = value => value == null ? 'No data' : `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 2 }).format(value)} bps`;
  const card = document.createElement('div');
  card.className = 'spread-chart';
  const grid = [0, 20, 40, 60, 80, 100].map(value => `<line x1="${left}" x2="${width - right}" y1="${y(value)}" y2="${y(value)}" stroke="var(--line)"/><text x="${left - 8}" y="${y(value) + 4}" text-anchor="end">${value}</text>`).join('');
  let ticks = '';
  for (let hour = 0; hour < hours; hour += step) {
    const date = stamp(hour);
    ticks += `<text x="${x(hour)}" y="${height - 30}" text-anchor="middle">${date.slice(11, 13)}:00</text>`;
    if (hour % 24 === 0) ticks += `<text x="${x(hour)}" y="${height - 12}" text-anchor="middle">${date.slice(5, 10)}</text>`;
  }
  const series = thresholds.map((threshold, index) => {
    let path = '', connected = false, dots = '';
    for (let hour = 0; hour < hours; hour++) {
      const value = buckets.get(hour)?.[`spread_bps_${threshold}`];
      if (value == null || !Number.isFinite(value)) { connected = false; continue; }
      path += `${connected ? 'L' : 'M'}${x(hour)},${y(value)} `;
      dots += `<circle cx="${x(hour)}" cy="${y(value)}" r="2"/>`;
      connected = true;
    }
    return `<g class="spread-series"><path d="${path}" fill="none" stroke="${colors[index]}" stroke-width="2"/><g fill="${colors[index]}">${dots}</g></g>`;
  }).join('');
  card.innerHTML = `<h2>Hourly spreads <span class="source">bps · UTC</span></h2>
    <div class="chart-legend">${labels.map((label, index) => `<span><i style="background:${colors[index]}"></i>${label}</span>`).join('')}</div>
    <div class="chart-scroll"><svg style="min-width: ${(width > 1000 ? width : 640) * 0.7}px" viewBox="0 0 ${width} ${height}" role="img" aria-label="Hourly spreads for $100, $1k, $10k and $100k, 0 to 100 basis points, UTC">
      <defs><clipPath id="spread-clip"><rect x="${left}" y="${top}" width="${plotWidth}" height="${plotHeight}"/></clipPath></defs>
      <g fill="var(--muted)" font-size="11">${grid}${ticks}</g>
      <g clip-path="url(#spread-clip)">${series}</g>
      <line class="cursor" y1="${top}" y2="${height - bottom}" stroke="var(--muted)" stroke-dasharray="3 3" visibility="hidden"/>
      <rect class="hover-area" x="${left}" y="${top}" width="${plotWidth}" height="${plotHeight}" fill="transparent" tabindex="0" role="slider" aria-label="Hourly bucket; use arrow keys" aria-valuemin="0" aria-valuemax="${hours - 1}" aria-valuenow="0"/>
    </svg></div><div class="chart-tooltip" role="tooltip" hidden></div>`;
  container.append(card);
  const svg = card.querySelector('svg'), area = card.querySelector('.hover-area');
  const tooltip = card.querySelector('.chart-tooltip'), cursor = card.querySelector('.cursor');
  let selected = 0;
  function show(hour) {
    selected = Math.max(0, Math.min(hours - 1, hour));
    const row = buckets.get(selected), date = stamp(selected);
    tooltip.textContent = `${date.slice(0, 10)} ${date.slice(11, 13)}:00 UTC\n` + thresholds.map((n, i) => `${labels[i]}: ${fmt(row?.[`spread_bps_${n}`])}`).join('\n');
    tooltip.hidden = false;
    tooltip.style.top = '42px';
    tooltip.style.left = selected > (hours - 1) / 2 ? '16px' : 'auto';
    tooltip.style.right = selected > (hours - 1) / 2 ? 'auto' : '16px';
    cursor.setAttribute('x1', x(selected)); cursor.setAttribute('x2', x(selected));
    cursor.setAttribute('visibility', 'visible');
    area.setAttribute('aria-valuenow', selected);
    area.setAttribute('aria-valuetext', tooltip.textContent);
  }
  const hide = () => { tooltip.hidden = true; cursor.setAttribute('visibility', 'hidden'); };
  area.addEventListener('pointermove', event => {
    const point = new DOMPoint(event.clientX, event.clientY).matrixTransform(svg.getScreenCTM().inverse());
    show(Math.round((point.x - left) / plotWidth * (hours - 1)));
  });
  area.addEventListener('pointerleave', hide);
  area.addEventListener('focus', () => show(selected));
  area.addEventListener('blur', hide);
  area.addEventListener('keydown', event => {
    if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      event.preventDefault(); show(selected + (event.key === 'ArrowRight' ? 1 : -1));
    }
  });
}
