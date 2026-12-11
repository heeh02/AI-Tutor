// Browser transport for the product scene. All requests use the current origin and caller's cancellation signal.

import { fail } from './companion-scene-contract.js';

const routes = { register: 'renderer/register', observe: 'renderer/observe', plan: 'motion/plan',
  claim: 'motion/claim', receipt: 'motion/receipt', cancel: 'motion/execution/cancel', status: 'motion/execution/status' };
async function http(path, body, signal, keepalive = false) {
  if (signal?.aborted) throw fail('cancelled');
  const request = fetch('/api/companion/' + path, { method: body ? 'POST' : 'GET', credentials: 'same-origin',
    cache: 'no-store', signal, keepalive, ...(body ? { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : {})
  }).then(async response => ({ status: response.status, body: await response.json() }));
  if (!signal) return request;
  // A delayed body reader may settle after local retirement. End our wait immediately.
  return new Promise((resolve, reject) => {
    const abort = () => reject(fail('cancelled'));
    signal.addEventListener('abort', abort, { once: true });
    request.then(value => { signal.removeEventListener('abort', abort); resolve(value); },
      cause => { signal.removeEventListener('abort', abort); reject(cause); });
    if (signal.aborted) abort();
  });
}

export function responseBody(response) {
  if (response.status < 200 || response.status >= 300) {
    throw Object.assign(fail(response.body?.detail || 'scene_service_unavailable'), { httpStatus: response.status });
  }
  return response.body;
}

export function requestWorld(signal) {
  return http('world', null, signal);
}

export function requestScene(operation, body, signal, keepalive = false) {
  return http('scene/' + operation, body, signal, keepalive);
}

// C1 needs the original HTTP status for its own acknowledgement and recovery checks.
export function sendMotion(operation, body, { signal }) {
  return http(routes[operation], body, signal);
}
