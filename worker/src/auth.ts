import type { Env } from './types';

export function extractBearerToken(request: Request): string | null {
  const header = request.headers.get('Authorization');
  if (!header) return null;
  const match = /^Bearer\s+(.+)$/i.exec(header.trim());
  return match ? match[1].trim() : null;
}

export async function timingSafeEqual(a: string, b: string): Promise<boolean> {
  const enc = new TextEncoder();
  const [ha, hb] = await Promise.all([
    crypto.subtle.digest('SHA-256', enc.encode(a)),
    crypto.subtle.digest('SHA-256', enc.encode(b)),
  ]);
  const ba = new Uint8Array(ha);
  const bb = new Uint8Array(hb);
  let diff = 0;
  for (let i = 0; i < ba.length; i++) {
    diff |= ba[i] ^ bb[i];
  }
  return diff === 0;
}

export async function verifyAgentAuth(request: Request, env: Env): Promise<boolean> {
  const expected = env.AGENT_TOKEN?.trim();
  if (!expected) return false;
  const provided = extractBearerToken(request);
  if (!provided) return false;
  return timingSafeEqual(provided, expected);
}

export function isDashboardAuthRequired(env: Env): boolean {
  return Boolean(env.DASHBOARD_TOKEN && env.DASHBOARD_TOKEN.trim().length > 0);
}

export async function verifyDashboardAuth(request: Request, env: Env): Promise<boolean> {
  const expected = env.DASHBOARD_TOKEN?.trim();
  if (!expected) return true;
  const provided = extractBearerToken(request);
  if (!provided) return false;
  return timingSafeEqual(provided, expected);
}
