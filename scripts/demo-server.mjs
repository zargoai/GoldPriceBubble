import http from 'node:http';

// Deliberately synthetic data for UI exploration and documentation screenshots.
const fields = {
  comex: ['hf_GC', '纽约金', '$'], lbma: ['hf_XAU', '伦敦金', '$'],
  autd: ['gds_AUTD', '黄金延期', '¥'], lbma_jd: ['XAUUSD', '伦敦金参考', '$'],
  sge: ['SGEAUTD', '上海金参考', '¥'], cnh: ['fx_susdcny', '离岸人民币', '¥'],
  cmbc: ['CMBC', '积存金参考', '¥'], xag: ['hf_XAG', '伦敦银', '$'],
};
const values = [4150.8, 4138.6, 938.42, 4138.2, 939.15, 7.08, 942.6, 49.35];
const now = Date.now();
const format = ms => new Date(ms + 8 * 3600000).toISOString().slice(0, 16).replace('T', ' ');
function series(market, bucket) {
  const hourly = bucket !== 'today';
  const interval = (hourly ? 60 : 5) * 60000;
  const count = hourly ? 168 : 144;
  const last = Math.floor(now / interval) * interval - interval;
  const base = market === 'cny' ? 932 : 4100;
  const scale = market === 'cny' ? 0.11 : 0.6;
  return Array.from({ length: count }, (_, i) => {
    const open = base + i * scale * 0.45 + Math.sin(i * 0.2) * scale * 6;
    const close = open + Math.sin(i * 0.73) * scale * 2;
    const round = n => Math.round(n * 100) / 100;
    return [format(last - (count - 1 - i) * interval), round(open), round(Math.max(open, close) + scale * 2), round(Math.min(open, close) - scale * 2), round(close)];
  });
}
const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://127.0.0.1');
  res.setHeader('Access-Control-Allow-Origin', '*');
  if (url.pathname === '/stream') {
    res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache' });
    res.write(`event: schema\ndata: ${Object.keys(fields).join(',')}\n\n`);
    const send = () => res.write(`data: ${values.join(',')}\n\n`);
    send();
    const timer = setInterval(send, 2000);
    req.on('close', () => clearInterval(timer));
    return;
  }
  res.setHeader('Content-Type', 'application/json; charset=utf-8');
  if (url.pathname === '/fields') return res.end(JSON.stringify(fields));
  const match = url.pathname.match(/^\/kline\/(usd|cny)\/(today|recent|full|daily_new)\.json$/);
  if (match) return res.end(JSON.stringify(series(match[1], match[2])));
  if (['/health', '/ping', '/api/v2/heartbeat'].includes(url.pathname)) return res.end('{"status":"demo"}');
  res.writeHead(404); res.end('{"error":"Not available in the local demo"}');
});
server.listen(18869, '127.0.0.1', () => process.stdout.write('Synthetic GoldPrice demo: http://127.0.0.1:18869 (no external data)\n'));
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => server.close(() => process.exit(0)));
