import '../robot-companion.js';
import { CompanionExecutionBridge } from '../companion-execution-bridge.js';

const robot = document.querySelector('ai-tutor-robot');
const identity = { namespace: 'simulator', learner_id: 'synthetic-browser-learner',
  learner_epoch: 1, session_id: 'synthetic-browser-session', generation: 1 };
const receipts = [];
const events = [];
const grants = [];
const bridge = new CompanionExecutionBridge({ robot,
  contract: { version: 'synthetic-browser-adapter-only', commit_sha: '0'.repeat(40) },
  onEvent: event => events.push(event),
  transport: {
    plan: async request => ({ status: 'planned_only', request_id: request.request_id }),
    claim: async request => {
      const grant = { bridge_version: 'b_renderer_v1', status: 'authorized',
        identity: request.identity, renderer_instance_id: request.renderer_instance_id,
        execution_epoch: request.execution_epoch, rig_version: request.rig_version,
        request_id: request.request_id, execution_id: `exec-${crypto.randomUUID()}`,
        deadline_ms: performance.now() + 5000, source: 'explicit_user',
        plan: { protocol_version: 1, plan_id: request.request_id, duration_ms: 1200,
          action: 'wave', root_motion: { kind: 'stay' }, keyframes: [] } };
      grants.push(structuredClone(grant));
      return grant;
    },
    cancel: async () => ({ cancelled: true }),
    receipt: async receipt => { receipts.push(structuredClone(receipt)); return { ...receipt, accepted: true }; },
  },
});

window.rendererHarness = {
  robot, bridge, receipts, events, grants,
  start: async () => {
    const bound = bridge.bind(identity);
    if (!bound.ok) return bound;
    return bridge.requestWave({ binding: bound.binding });
  },
  snapshot: () => ({ motion: robot.getMotionSnapshot(), pose: robot.getPoseSnapshot(),
    bridge: bridge.snapshot(), receipts: structuredClone(receipts) }),
};
