// Live quotes are display-only; cached historical OHLC rows are never rewritten.
function withLiveQuote(rows, { range, type, price, receivedAt, now = Date.now() }) {
  const fallback = { rows, liveIndex: -1, livePrice: null };
  if (range !== 0 || !rows.length || !Number.isFinite(price) || price <= 0
    || !Number.isFinite(receivedAt) || now < receivedAt || now - receivedAt > 120000) return fallback;
  const date = new Date(now);
  const start = new Date(now);
  if (start.getHours() < 6) start.setDate(start.getDate() - 1);
  start.setHours(6, 0, 0, 0);
  const lastTime = new Date(String(rows.at(-1)[0]).replace(' ', 'T')).getTime();
  if (!Number.isFinite(lastTime) || lastTime < start.getTime() || lastTime > now) return fallback;
  if (type !== 'line') return { ...fallback, livePrice: price };
  const pad = value => String(value).padStart(2, '0');
  const timestamp = `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
  return {
    rows: [...rows, [timestamp, price, price, price, price, 0]],
    liveIndex: rows.length,
    livePrice: price,
  };
}

export { withLiveQuote };
