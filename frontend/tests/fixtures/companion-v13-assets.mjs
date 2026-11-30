import assert from 'node:assert/strict';
import { assertRelease, recordOwner, releasedOwner, selector } from './companion-v13-page.mjs';

export function instrumentAssets(sizes) {
  const asset = url => typeof url === 'string' && url.match(/\/assets\/(whale-child\.glb|whale-full\.png|whale-lips\.png)$/)?.[1];
  const sha = async buffer => [...new Uint8Array(await crypto.subtle.digest('SHA-256', buffer))]
    .map(v => v.toString(16).padStart(2, '0')).join('');
  const fetch = window.fetch, buffer = Response.prototype.arrayBuffer, blob = Response.prototype.blob;
  const urls = new Map(), responses = new WeakMap(), bodies = [], imported = new WeakMap(), elements = new WeakMap();
  let serial = 0;
  const mountKey = el => {
    if (!el) return null;
    if (!elements.has(el)) elements.set(el, ++serial);
    return elements.get(el) + '/' + el._mountGeneration;
  };
  window.__v13assets = { urls, bodies, imported, mountKey };
  document.addEventListener('characterready', e => {
    if (e.detail?.source === 'local-glb' && e.detail?.character === 'whale') imported.set(e.target, mountKey(e.target));
  }, true);
  window.fetch = function(...args) {
    const name = asset(typeof args[0] === 'string' ? args[0] : args[0]?.url);
    const robot = name && document.querySelector('main ai-tutor-robot');
    const owner = name && mountKey(robot), renderer_at_fetch = robot?._rendererInstanceId ?? null;
    const result = fetch.apply(this, args);
    if (name) void result.then(res => responses.set(res, { name, owner, renderer_at_fetch, status: res.status })).catch(() => {});
    return result;
  };
  function remember(res, bytes) {
    const record = responses.get(res);
    if (!record || bodies.length >= 12) return;
    const row = { ...record, bytes: bytes.byteLength, sha256: null };
    bodies.push(row);
    void sha(bytes).then(hash => { row.sha256 = hash; }).catch(() => {});
  }
  Response.prototype.arrayBuffer = async function(...args) {
    const bytes = await buffer.apply(this, args);
    remember(this, bytes);
    return bytes;
  };
  Response.prototype.blob = async function(...args) {
    const out = await blob.apply(this, args);
    if (responses.has(this)) void out.arrayBuffer().then(bytes => remember(this, bytes)).catch(() => {});
    return out;
  };
  const original = URL.createObjectURL;
  URL.createObjectURL = function(b) {
    const url = original.call(this, b);
    if (b instanceof Blob && sizes.includes(b.size) && urls.size < 12) {
      const state = { sha256: null };
      urls.set(url, state);
      void b.arrayBuffer().then(sha).then(value => { state.sha256 = value; }).catch(() => {});
    }
    return url;
  };
}

function materialSnapshot(robot) {
  const { urls, bodies, imported, mountKey } = window.__v13assets, group = robot._characters?.whale;
  const key = { GLTF_MAT_C02_Skin_Full: 'full', GLTF_MAT_C02_Projected_Lips: 'lips' }, maps = { full: [], lips: [] };
  group?.root.traverseVisible(node => {
    if (!node.isMesh) return;
    for (const m of [].concat(node.material ?? [])) {
      const which = key[m.name];
      if (!which || !m.visible || m.opacity <= 0) continue;
      const image = m.map?.image;
      maps[which].push({ mesh: node.name.slice(0, 80), width: image?.width, height: image?.height,
        hash: urls.get(image?.currentSrc || image?.src)?.sha256 ?? null });
    }
  });
  return { mount: mountKey(robot), renderer_at_sample: robot._rendererInstanceId, imported: imported.get(robot) === mountKey(robot),
    shown: Boolean(group?.root.visible && !robot._characters?.robot?.root.visible), maps,
    bodies: bodies.filter(r => r.owner === mountKey(robot)), graphics: robot.getRendererDiagnostics() };
}

async function completedTexturedFrame(robot, pins) {
  const seen = window.__v13assets, renderer = robot._renderer, gl = renderer.getContext();
  const group = robot._characters.whale.root, mount = seen.mountKey(robot);
  const names = { GLTF_MAT_C02_Skin_Full: 'whale-full.png', GLTF_MAT_C02_Projected_Lips: 'whale-lips.png' };
  const proof = { status: 'unconfirmed', mount, ready_at_ms: performance.now(), frame: null, meshes: {},
    meter_draws_at_readiness: robot.getRendererDiagnostics().gpu_completed_draws };
  const restore = [];
  let fence, timer, raf, scheduled = false, ended = false;
  return new Promise(resolve => {
    function finish(status) {
      if (ended) return;
      ended = true;
      clearTimeout(timer);
      cancelAnimationFrame(raf);
      if (fence && !gl.isContextLost()) gl.deleteSync(fence);
      for (const release of restore) release();
      proof.status = status;
      resolve(proof);
    }
    function poll() {
      if (!robot.isConnected || seen.mountKey(robot) !== mount || robot._renderer !== renderer || !group.visible) return finish('mount_changed');
      if (gl.isContextLost()) return finish('context_lost');
      const status = gl.clientWaitSync(fence, 0, 0);
      if (status === gl.WAIT_FAILED) return finish('gpu_wait_failed');
      if (status === gl.ALREADY_SIGNALED || status === gl.CONDITION_SATISFIED) {
        proof.completed_at_ms = performance.now();
        proof.wait_ms = proof.completed_at_ms - proof.submitted_at_ms;
        proof.within_250ms = proof.wait_ms <= 250;
        return finish('completed');
      }
      raf = requestAnimationFrame(poll);
    }
    group.traverseVisible(mesh => {
      if (!mesh.isMesh || ![].concat(mesh.material ?? []).some(m => Object.hasOwn(names,m.name))) return;
      const original = mesh.onAfterRender, own = Object.hasOwn(mesh,'onAfterRender');
      function afterRender(...args) {
        original.apply(this, args);
        const [source, scene, , , material] = args;
        if (ended || scheduled || source !== renderer || scene !== robot._scene) return;
        const file = names[material.name], image = material.map?.image;
        const hash = seen.urls.get(image?.currentSrc || image?.src)?.sha256;
        if (!file || hash !== pins[file]) return;
        if (proof.frame !== source.info.render.frame) { proof.frame = source.info.render.frame; proof.meshes = {}; }
        proof.meshes[file] = { name: this.name.slice(0,80), sha256: hash };
        if (Object.keys(proof.meshes).length !== 2) return;
        scheduled = true;
        queueMicrotask(() => {
          if (ended) return;
          if (!robot.isConnected || robot._renderer !== renderer || gl.isContextLost()) return finish('context_changed');
          proof.submitted_at_ms = performance.now();
          fence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
          if (!fence) return finish('gpu_fence_unavailable');
          gl.flush();
          poll();
        });
      }
      mesh.onAfterRender = afterRender;
      restore.push(() => {
        if (mesh.onAfterRender !== afterRender) return;
        if (own) mesh.onAfterRender = original;
        else delete mesh.onAfterRender;
      });
    });
    timer = setTimeout(() => finish(fence ? 'gpu_timeout' : 'textured_frame_missing'), 8000);
  });
}

export async function materialRemount(page, origin, pins, sizes, result) {
  await page.addInitScript(instrumentAssets, [sizes['whale-full.png'], sizes['whale-lips.png']]);
  await page.goto(origin + '/#/home', { waitUntil: 'domcontentloaded' });
  result.mounts = [];
  for (let i = 0; i < 2; i++) {
    const robot = page.locator('main.home-view ai-tutor-robot').first();
    await robot.locator('canvas').waitFor();
    if (await robot.getAttribute('character') !== 'whale') await page.locator('main.home-view .robot-character-switch').click();
    const entry = { index: i + 1 };
    result.mounts.push(entry);
    try {
      await page.waitForFunction(() => {
        const el = document.querySelector('main.home-view ai-tutor-robot');
        const seen = window.__v13assets;
        const rows = seen.bodies.filter(b => b.owner === seen.mountKey(el) && b.sha256);
        const hashes = [...seen.urls.values()].filter(v => v.sha256);
        return seen.imported.get(el) === seen.mountKey(el) && new Set(rows.map(v => v.name)).size === 3 && hashes.length >= 2
          && el._characters?.whale?.root.visible
          && (() => {
            const mats = new Set();
            el._characters.whale.root.traverseVisible(n => {
              for (const m of [].concat(n.material ?? [])) if (seen.urls.get(m.map?.image?.currentSrc || m.map?.image?.src)?.sha256) mats.add(m.name);
            });
            return mats.has('GLTF_MAT_C02_Skin_Full') && mats.has('GLTF_MAT_C02_Projected_Lips');
          })();
      }, undefined, { timeout: 18000 });
      entry.draw = await robot.evaluate(completedTexturedFrame, pins);
      assert.equal(entry.draw.status, 'completed', 'a frame containing both pinned whale textures must complete on the GPU');
      assert.ok(entry.draw.submitted_at_ms >= entry.draw.ready_at_ms && entry.draw.completed_at_ms >= entry.draw.submitted_at_ms);
    } finally { entry.asset = await robot.evaluate(materialSnapshot).catch(() => null); }
    const asset = entry.asset;
    assert.equal(asset.imported && asset.shown, true);
    for (const [name,pin] of Object.entries(pins)) {
      const body = asset.bodies.filter(b => b.name === name);
      assert.equal(body.length, 1, name + ' actual consumed responses for this mount');
      assert.deepEqual([body[0].bytes, body[0].sha256], [sizes[name], pin]);
      assert.ok(body[0].status >= 200 && body[0].status < 300);
    }
    for (const [key, mats] of Object.entries(asset.maps)) {
      assert.ok(mats.length && mats.every(m => m.hash === pins['whale-' + key + '.png'] && m.width > 0 && m.height > 0), key);
    }
    entry.before = await page.evaluate(recordOwner);
    await page.locator('main.home-view [data-scene-open]').click();
    await page.locator(selector + ' [data-scene-layout]').waitFor();
    entry.released = await page.evaluate(releasedOwner);
    assertRelease(entry.released, true);
    if (i === 0) {
      await page.locator('[data-scene-close]').click();
      await page.locator('main.home-view').waitFor();
    }
  }
  assert.notEqual(result.mounts[0].asset.mount, result.mounts[1].asset.mount);
}
