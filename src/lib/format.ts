// 时间显示：“今天 17:00”“昨天 09:30”“12月5日 17:00”“3 分钟前”

const pad = (n: number) => String(n).padStart(2, "0");

function dayDiff(d: Date, now: Date): number {
  const a = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const b = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  return Math.round((b - a) / 86_400_000);
}

export function fmtTime(ts: number, now = new Date()): string {
  const d = new Date(ts * 1000);
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  const diff = dayDiff(d, now);
  if (diff === 0) return `今天 ${hm}`;
  if (diff === 1) return `昨天 ${hm}`;
  if (diff === -1) return `明天 ${hm}`;
  const year = d.getFullYear() === now.getFullYear() ? "" : `${d.getFullYear()}年`;
  return `${year}${d.getMonth() + 1}月${d.getDate()}日 ${hm}`;
}

export function fmtPeriod(start: number, end: number): string {
  return `${fmtTime(start)} – ${fmtTime(end)}`;
}

export function ago(ts: number, nowMs = Date.now()): string {
  const s = Math.max(0, Math.round(nowMs / 1000 - ts));
  if (s < 60) return "刚刚";
  if (s < 3600) return `${Math.floor(s / 60)} 分钟前`;
  if (s < 86_400) return `${Math.floor(s / 3600)} 小时前`;
  return `${Math.floor(s / 86_400)} 天前`;
}
