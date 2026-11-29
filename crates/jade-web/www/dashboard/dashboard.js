const coreRepo = 'https://github.com/jade-rs/jade-core';
const platforms = { mac: 'Mac', windows: 'Windows' };
const kinds = { shared: 'Cross-platform baseline', baseline: 'Platform baseline', archive: 'Archived observation' };
const pageSize = 20;
const number = new Intl.NumberFormat('en-US');
const versionOrder = new Intl.Collator('en', { numeric: true });
const get = id => document.getElementById(id);

function element(tag, content, className) {
  const node = document.createElement(tag);
  if (content !== undefined) node.textContent = content;
  if (className) node.className = className;
  return node;
}

function option(select, value, label) {
  select.add(new Option(label, value));
}

function modeLabel(mode) {
  if (mode === 'unset') return 'Unset';
  if (mode === 'unknown') return 'Unknown';
  return mode;
}

function versionLabel(row) {
  return row.version || 'Version unrecorded';
}

function versionDescription(row) {
  const build = row.build ? ` (${row.build})` : '';
  return `${platforms[row.platform]} ${versionLabel(row)}${build}`;
}

function showVersion(container, row) {
  container.append(element('span', versionLabel(row), 'version-label'));
  if (row.build) container.append(element('span', row.build, 'version-build'));
}

function versionKey(row) {
  return [row.platform, row.version, row.build].map(value => value || '').join('/');
}

function modesFor(rows) {
  const modes = new Set(['11', '12', '14', '15', ...rows.map(row => row.mode)]);
  return [...modes].sort((a, b) => {
    const order = mode => mode === 'unknown' ? Infinity : mode === 'unset' ? Number.MAX_SAFE_INTEGER : Number(mode);
    return order(a) - order(b);
  });
}

function groupVersions(rows) {
  const buckets = new Map();
  for (const row of rows) {
    const key = versionKey(row);
    if (!buckets.has(key)) buckets.set(key, { sample: row, rows: [] });
    buckets.get(key).rows.push(row);
  }
  return [...buckets.values()].sort(({ sample: a }, { sample: b }) =>
    a.platform.localeCompare(b.platform) ||
    Number(Boolean(b.version)) - Number(Boolean(a.version)) ||
    versionOrder.compare(b.version || '', a.version || '') ||
    versionOrder.compare(b.build || '', a.build || ''));
}

function matrixCell(bucket, matches, mode, drillDown) {
  const cell = element('td');
  if (!matches.length) {
    cell.append(element('span', '0', 'zero'));
    return cell;
  }
  const button = element('button', number.format(matches.length), 'count');
  button.type = 'button';
  const label = `${versionDescription(bucket.sample)}, ${mode ? `mode ${modeLabel(mode)}` : 'all modes'}, ${number.format(matches.length)} references`;
  button.setAttribute('aria-label', label);
  button.addEventListener('click', () => drillDown(bucket, mode));

  if (mode) {
    cell.append(button);
    return cell;
  }

  const body = element('div', undefined, 'matrix-total');
  const stack = element('span', undefined, 'stacked');
  const segments = Object.keys(kinds).map(kind => ({ kind, count: matches.filter(row => row.kind === kind).length }));
  const breakdown = segments.map(({ kind, count }) => `${kinds[kind]} ${number.format(count)}`).join(', ');
  stack.setAttribute('aria-hidden', 'true');
  button.setAttribute('aria-label', `${label}. ${breakdown}`);
  body.title = breakdown;
  for (const { kind, count } of segments) {
    if (!count) continue;
    const segment = element('span', undefined, kind);
    segment.style.flexGrow = count;
    stack.append(segment);
  }
  body.append(stack, button);
  cell.append(body);
  return cell;
}

function renderMatrix(versions, modes, drillDown) {
  const head = element('tr');
  for (const label of ['Word version', ...modes.map(modeLabel), 'Breakdown / total']) {
    const header = element('th', label);
    header.scope = 'col';
    head.append(header);
  }
  get('matrix-head').append(head);

  const table = get('matrix-body').parentElement;
  get('matrix-body').remove();
  for (const [platform, label] of Object.entries(platforms)) {
    const body = element('tbody');
    const group = element('tr', undefined, 'group');
    const title = element('th', label);
    title.scope = 'rowgroup';
    title.colSpan = modes.length + 2;
    group.append(title);
    body.append(group);

    for (const bucket of versions.filter(({ sample }) => sample.platform === platform)) {
      const line = element('tr');
      const header = element('th');
      header.scope = 'row';
      showVersion(header, bucket.sample);
      line.append(header);
      for (const mode of modes) {
        line.append(matrixCell(bucket, bucket.rows.filter(row => row.mode === mode), mode, drillDown));
      }
      line.append(matrixCell(bucket, bucket.rows, '', drillDown));
      body.append(line);
    }
    table.append(body);
  }
}

function evidenceUrl(core, path) {
  return `${coreRepo}/blob/${core}/${path.split('/').map(encodeURIComponent).join('/')}`;
}

function evidenceRow(row, core) {
  const item = element('tr');
  const name = element('td', row.name);
  const digest = element('code', row.sha256.slice(0, 12), 'digest');
  digest.title = row.sha256;
  name.append(digest);
  const version = element('td', platforms[row.platform]);
  showVersion(version, row);
  const kind = element('td');
  const badge = element('span', kinds[row.kind], 'badge');
  badge.dataset.kind = row.kind;
  kind.append(badge);
  const source = element('td');
  const link = element('a', 'GitHub ↗');
  link.href = evidenceUrl(core, row.evidence);
  link.setAttribute('aria-label', `View the source for ${row.name} on GitHub`);
  source.append(link);
  item.append(name, version, element('td', modeLabel(row.mode)), kind, source);
  return item;
}

function downloadCsv(rows, core) {
  const headings = ['document', 'platform', 'word_version', 'word_build', 'compatibility_mode', 'kind', 'sha256', 'evidence'];
  const fields = rows.map(row => [row.name, platforms[row.platform], row.version, row.build,
    row.mode, row.kind, row.sha256, evidenceUrl(core, row.evidence)]);
  const quote = value => {
    const text = String(value ?? '');
    const escaped = /^[=+\-@\t\r\n]/.test(text) ? `'${text}` : text;
    return `"${escaped.replaceAll('"', '""')}"`;
  };
  const csv = [headings, ...fields].map(line => line.map(quote).join(',')).join('\r\n');
  const url = URL.createObjectURL(new Blob(['\ufeff', csv], { type: 'text/csv;charset=utf-8' }));
  const link = element('a');
  link.href = url;
  link.download = `word-compat-${core.slice(0, 12)}.csv`;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function initialize({ core, rows, sharedSources }) {
  const versions = groupVersions(rows);
  const modes = modesFor(rows);
  const revision = get('revision');
  revision.textContent = core.slice(0, 12);
  revision.href = `${coreRepo}/commit/${core}`;
  get('registry-link').href = evidenceUrl(core, 'tests/word-oracle/platform-coordinates.json');
  get('ci-link').href = `${coreRepo}/commit/${core}/checks`;
  get('shared-total').textContent = number.format(sharedSources);
  for (const [platform, prefix] of [['mac', 'mac'], ['windows', 'win']]) {
    const platformRows = rows.filter(row => row.platform === platform);
    const known = new Set(platformRows.map(row => row.version).filter(Boolean));
    const unknown = platformRows.filter(row => !row.version).length;
    get(`${prefix}-total`).textContent = number.format(platformRows.length);
    const missing = unknown ? ` · ${number.format(unknown)} unrecorded` : '';
    const label = known.size === 1 ? 'version' : 'versions';
    get(`${prefix}-versions`).textContent = `${number.format(known.size)} ${label}${missing}`;
  }

  const query = get('query');
  const version = get('version');
  const mode = get('mode');
  const kind = get('kind');
  const previous = get('previous');
  const next = get('next');
  const download = get('download');
  let results = rows;
  let page = 1;

  for (const { sample } of versions) option(version, versionKey(sample), versionDescription(sample));
  for (const item of modes) option(mode, item, modeLabel(item));
  for (const [key, label] of Object.entries(kinds)) option(kind, key, label);

  function renderResults() {
    const start = (page - 1) * pageSize;
    const last = Math.min(start + pageSize, results.length);
    const totalPages = Math.max(1, Math.ceil(results.length / pageSize));
    const count = results.length ? `${number.format(start + 1)}–${number.format(last)} of ${number.format(results.length)}` : '0 references';
    get('result-count').textContent = count;
    get('result-body').replaceChildren(...results.slice(start, last).map(row => evidenceRow(row, core)));
    get('empty').hidden = results.length > 0;
    get('page-indicator').textContent = `${number.format(page)} / ${number.format(totalPages)}`;
    download.disabled = !results.length;
    previous.disabled = page === 1;
    next.disabled = page >= totalPages;
  }

  function filter() {
    const terms = query.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
    results = rows.filter(row => (!version.value || versionKey(row) === version.value) &&
      (!mode.value || row.mode === mode.value) && (!kind.value || row.kind === kind.value) &&
      terms.every(term => row.name.toLowerCase().includes(term) || row.sha256.includes(term)));
    page = 1;
    renderResults();
  }

  const form = get('filters');
  form.addEventListener('submit', event => event.preventDefault());
  form.addEventListener('input', filter);
  form.addEventListener('reset', () => setTimeout(filter, 0));
  previous.addEventListener('click', () => { page -= 1; renderResults(); });
  next.addEventListener('click', () => { page += 1; renderResults(); });
  download.addEventListener('click', () => downloadCsv(results, core));

  renderMatrix(versions, modes, (bucket, selectedMode) => {
    query.value = '';
    version.value = versionKey(bucket.sample);
    mode.value = selectedMode;
    kind.value = '';
    filter();
    get('evidence-title').focus({ preventScroll: true });
    location.hash = 'evidence';
    get('evidence').scrollIntoView({ block: 'start' });
  });
  filter();
}

const status = get('load-status');
try {
  const response = await fetch('data.json');
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const data = await response.json();
  if (data.schema !== 1 || !Array.isArray(data.rows) || !data.rows.length || !/^[a-f0-9]{40}$/.test(data.core)) {
    throw new Error('Unexpected evidence schema');
  }
  initialize(data);
  status.hidden = true;
} catch (error) {
  console.error(error);
  status.textContent = 'Word evidence could not be loaded. Reload the page to try again.';
  get('revision').textContent = 'GitHub';
}
