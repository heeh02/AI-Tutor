import * as THREE from './vendor/three/three.module.min.js';

export const PANEL_PX = Object.freeze({ width: 1024, height: 704 });
/** Physical width of the card in metres; the height keeps the canvas aspect. */
export const PANEL_WIDTH_M = 0.6;

const C = Object.freeze({
  ink: '#111f45', ink2: '#3b4a6b', ink3: '#5d6984', ink4: '#8a94ab',
  navy950: '#0b1533', navy800: '#1a2b5c', navy700: '#24376f', navy600: '#34508f',
  blue600: '#2b56c4', blue300: '#a8c0ee', blue100: '#e8eefb',
  gold700: '#85642f', gold500: '#b48c4c', gold300: '#dcc79c', gold100: '#f7f0e2',
  rose600: '#b8304e', rose100: '#fbedf0', sage600: '#2b7a68', sage100: '#e6f3ee',
  pearl50: '#f8fafd', pearl100: '#f1f5fa', pearl200: '#e6ecf5',
  hairline: 'rgba(17,31,69,.14)',
});

const TONES = Object.freeze({
  idle: { fill: C.pearl200, dot: C.navy600, text: C.ink2 },
  working: { fill: C.gold100, dot: C.gold500, text: C.gold700 },
});

// The room reads already shown replies. Sending returns to the normal page,
// where the existing text presentation and delivery checks run.
export function panelModel(state, index, page = 0) {
  const en = state.lang === 'en';
  const replies = state.replies ?? [];
  const reply = replies[index];
  return {
    page, lang: state.lang,
    tone: state.canStop ? 'working' : 'idle',
    status: en ? 'Conversation review' : '会话回顾',
    reply: reply?.text || (en ? 'Replies already shown in this conversation appear here.' : '在对话页已经显示的回复会出现在这里。'),
    replyIsPlaceholder: !reply,
    heard: state.draft ? { label: en ? 'Current draft' : '当前草稿', text: state.draft,
      actions: [{ id: 'send', enabled: state.canSend, kind: 'primary',
        label: en ? 'Return and send' : '返回并发送' }] } : null,
    previous: { id: 'previous', enabled: index > 0, label: en ? 'Earlier' : '上一条' },
    next: { id: 'next', enabled: index + 1 < replies.length, label: en ? 'Later' : '下一条' },
    stop: state.canStop ? { id: 'stop', label: en ? 'Stop' : '停止' } : null,
    exit: { id: 'exit', label: en ? 'Exit room' : '离开房间' },
    hint: reply ? (index + 1) + ' / ' + replies.length : '',
  };
}

const NO_LINE_START = new Set('，。、；：？！）》」』】”’,.;:?!)]}%…·～');
const isWide = ch => /[ᄀ-ᅟ⺀-￯]/.test(ch);

/**
 * Breaks text into lines no wider than maxWidth. CJK breaks between any two
 * characters, Latin breaks at spaces when it can, and closing punctuation
 * never starts a line. measure(text) returns a width.
 */
export function wrapText(text, maxWidth, measure) {
  const lines = [];
  for (const paragraph of String(text ?? '').split(/\r?\n/)) {
    const chars = Array.from(paragraph.replace(/\s+/g, ' ').trim());
    if (!chars.length) {
      if (lines.length) lines.push('');
      continue;
    }
    let line = '';
    let lastSpace = -1;
    for (let i = 0; i < chars.length; i++) {
      const ch = chars[i];
      const next = line + ch;
      if (!line || measure(next) <= maxWidth || NO_LINE_START.has(ch)) {
        line = next;
        if (ch === ' ') lastSpace = line.length - 1;
        continue;
      }
      if (!isWide(ch) && ch !== ' ' && lastSpace > 0) {
        // Move the unfinished Latin word to the next line.
        lines.push(line.slice(0, lastSpace).trimEnd());
        line = line.slice(lastSpace + 1) + ch;
      } else {
        lines.push(line.trimEnd());
        line = ch === ' ' ? '' : ch;
      }
      lastSpace = line.lastIndexOf(' ');
    }
    if (line.trim()) lines.push(line.trimEnd());
  }
  while (lines.length && lines[lines.length - 1] === '') lines.pop();
  return lines;
}

/** Index of the region under a canvas point, or -1. */
export function hitRegion(regions, x, y) {
  for (let i = regions.length - 1; i >= 0; i--) {
    const r = regions[i];
    if (x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h) return i;
  }
  return -1;
}

const FONT = '"PingFang SC","HarmonyOS Sans SC","Noto Sans SC","Noto Sans CJK SC","Microsoft YaHei",system-ui,sans-serif';
const font = (size, weight = 500) => `${weight} ${size}px ${FONT}`;

function roundRect(ctx, x, y, w, h, r) {
  const radius = Math.min(r, h / 2, w / 2);
  ctx.beginPath();
  ctx.moveTo(x + radius, y);
  ctx.arcTo(x + w, y, x + w, y + h, radius);
  ctx.arcTo(x + w, y + h, x, y + h, radius);
  ctx.arcTo(x, y + h, x, y, radius);
  ctx.arcTo(x, y, x + w, y, radius);
  ctx.closePath();
}

/** The card mesh plus its canvas; update() redraws only on change. */
export class XrPanel {
  constructor({ anisotropy = 1, width = PANEL_WIDTH_M } = {}) {
    this.canvas = document.createElement('canvas');
    this.canvas.width = PANEL_PX.width;
    this.canvas.height = PANEL_PX.height;
    this.ctx = this.canvas.getContext('2d');
    this.texture = new THREE.CanvasTexture(this.canvas);
    this.texture.colorSpace = THREE.SRGBColorSpace;
    this.texture.anisotropy = anisotropy;
    this.texture.minFilter = THREE.LinearMipmapLinearFilter;
    const height = width * PANEL_PX.height / PANEL_PX.width;
    this.material = new THREE.MeshBasicMaterial({ map: this.texture, transparent: true, alphaTest: 0.02, toneMapped: false });
    this.mesh = new THREE.Mesh(new THREE.PlaneGeometry(width, height), this.material);
    this.mesh.name = 'xr-panel';
    this.mesh.renderOrder = 2;
    this.regions = [];
    this.model = null;
    this.hover = null;
    this.pressed = null;
  }

  /** Redraws when the model, hover or pressed button changed. */
  update(model, hover = this.hover, pressed = this.pressed) {
    if (model === this.model && hover === this.hover && pressed === this.pressed) return false;
    this.model = model;
    this.hover = hover;
    this.pressed = pressed;
    this._draw();
    this.texture.needsUpdate = true;
    return true;
  }

  /** The enabled region under a uv point (0..1, v up), or null. */
  regionAt(uv) {
    const index = hitRegion(this.regions, uv.x * PANEL_PX.width, (1 - uv.y) * PANEL_PX.height);
    return index >= 0 ? this.regions[index] : null;
  }

  _button(ctx, region, kind, label) {
    const { x, y, w, h } = region;
    const hovered = this.hover === region.id && region.enabled;
    const pressed = this.pressed === region.id && region.enabled;
    ctx.save();
    if (hovered) {
      // The page's focus ring, drawn wide enough to read in the headset.
      roundRect(ctx, x - 5, y - 5, w + 10, h + 10, h / 2 + 5);
      ctx.strokeStyle = kind === 'danger' ? C.rose600 : C.blue600;
      ctx.lineWidth = 4;
      ctx.stroke();
    }
    ctx.globalAlpha = region.enabled ? 1 : 0.42;
    roundRect(ctx, x, y + (pressed ? 2 : 0), w, h, h / 2);
    if (kind === 'primary') {
      const g = ctx.createLinearGradient(0, y, 0, y + h);
      g.addColorStop(0, hovered ? C.navy700 : C.navy800);
      g.addColorStop(1, C.navy950);
      ctx.fillStyle = g;
      ctx.fill();
      ctx.strokeStyle = 'rgba(255,255,255,.18)';
      ctx.lineWidth = 2;
      ctx.stroke();
      ctx.fillStyle = '#ffffff';
    } else if (kind === 'danger') {
      ctx.fillStyle = hovered ? C.rose100 : '#ffffff';
      ctx.fill();
      ctx.strokeStyle = 'rgba(184,48,78,.45)';
      ctx.lineWidth = 2;
      ctx.stroke();
      ctx.fillStyle = C.rose600;
    } else {
      ctx.fillStyle = hovered ? C.blue100 : '#ffffff';
      ctx.fill();
      ctx.strokeStyle = hovered ? C.blue300 : C.hairline;
      ctx.lineWidth = 2;
      ctx.stroke();
      ctx.fillStyle = C.navy800;
    }
    ctx.font = font(26, 650);
    ctx.textBaseline = 'middle';
    ctx.textAlign = 'center';
    ctx.fillText(label, x + w / 2, y + h / 2 + 1 + (pressed ? 2 : 0));
    ctx.restore();
  }

  _draw() {
    const { ctx } = this;
    const { width: W, height: H } = PANEL_PX;
    const m = this.model;
    const pad = 40;
    this.regions = [];
    ctx.clearRect(0, 0, W, H);

    // Pearl card with a champagne rim.
    ctx.save();
    roundRect(ctx, 6, 6, W - 12, H - 12, 46);
    const card = ctx.createLinearGradient(0, 0, 0, H);
    card.addColorStop(0, 'rgba(255,255,255,.97)');
    card.addColorStop(1, 'rgba(241,245,250,.95)');
    ctx.fillStyle = card;
    ctx.fill();
    ctx.lineWidth = 3;
    ctx.strokeStyle = 'rgba(180,140,76,.5)';
    ctx.stroke();
    roundRect(ctx, 10, 10, W - 20, H - 20, 42);
    ctx.lineWidth = 2;
    ctx.strokeStyle = 'rgba(255,255,255,.9)';
    ctx.stroke();
    ctx.restore();
    if (!m) return;

    // Header: status pill and exit.
    const tone = TONES[m.tone] ?? TONES.idle;
    ctx.font = font(28, 650);
    const statusWidth = Math.min(ctx.measureText(m.status).width, W - pad * 2 - 220);
    roundRect(ctx, pad, pad, statusWidth + 76, 60, 30);
    ctx.fillStyle = tone.fill;
    ctx.fill();
    ctx.beginPath();
    ctx.arc(pad + 32, pad + 30, 8, 0, Math.PI * 2);
    ctx.fillStyle = tone.dot;
    ctx.fill();
    ctx.fillStyle = tone.text;
    ctx.textBaseline = 'middle';
    ctx.textAlign = 'left';
    ctx.fillText(m.status, pad + 54, pad + 31, statusWidth);

    const exit = { id: m.exit.id, enabled: true, x: W - pad - 168, y: pad, w: 168, h: 60 };
    this.regions.push(exit);
    this._button(ctx, exit, 'secondary', m.exit.label);

    const footerY = H - pad - 68;
    for (const [i, action] of [m.previous, m.next].entries()) {
      const region = { id: action.id, enabled: action.enabled, x: pad + i * 184, y: footerY, w: 168, h: 64 };
      this.regions.push(region);
      this._button(ctx, region, 'secondary', action.label);
    }
    if (m.stop) {
      const stop = { id: 'stop', enabled: true, x: W - pad - 132, y: footerY, w: 132, h: 64 };
      this.regions.push(stop);
      this._button(ctx, stop, 'danger', m.stop.label);
    }
    ctx.font = font(24, 500);
    ctx.fillStyle = C.ink3;
    ctx.textAlign = 'left';
    ctx.fillText(m.hint, pad + 376, footerY + 33);

    // The current desktop draft and its handoff.
    let bodyBottom = footerY - 26;
    if (m.heard) {
      ctx.font = font(30, 500);
      const textLines = m.heard.text ? wrapText(m.heard.text, W - pad * 2 - 56, s => ctx.measureText(s).width) : [];
      const shown = textLines.length > 3 ? ['…' + textLines.slice(-3)[0].slice(1), ...textLines.slice(-2)] : textLines;
      const hasActions = m.heard.actions.length > 0;
      const blockH = 28 + 34 + Math.max(1, shown.length) * 44 + (hasActions ? 84 : 12) + 8;
      const top = bodyBottom - blockH;
      roundRect(ctx, pad, top, W - pad * 2, blockH, 30);
      ctx.fillStyle = C.gold100;
      ctx.fill();
      ctx.lineWidth = 2;
      ctx.strokeStyle = C.gold300;
      ctx.stroke();
      ctx.font = font(24, 650);
      ctx.fillStyle = C.gold700;
      ctx.textBaseline = 'alphabetic';
      ctx.fillText(m.heard.label, pad + 28, top + 28 + 22);
      ctx.font = font(30, 500);
      ctx.fillStyle = C.ink;
      if (shown.length) {
        shown.forEach((line, i) => ctx.fillText(line, pad + 28, top + 28 + 34 + 30 + i * 44));
      } else {
        ctx.fillStyle = C.ink4;
        ctx.fillText('…', pad + 28, top + 28 + 34 + 30);
      }
      if (hasActions) {
        let x = W - pad - 24;
        const y = top + blockH - 24 - 60;
        for (const action of [...m.heard.actions].reverse()) {
          ctx.font = font(26, 650);
          const w = Math.max(132, ctx.measureText(action.label).width + 64);
          x -= w;
          const region = { id: action.id, enabled: action.enabled, x, y, w, h: 60 };
          this.regions.push(region);
          this._button(ctx, region, action.kind, action.label);
          x -= 14;
        }
      }
      bodyBottom = top - 22;
    }

    // The complete confirmed reply is readable one page at a time.
    const bodyTop = pad + 60 + 30;
    ctx.font = font(34, 500);
    const lineH = 54;
    const maxLines = Math.max(1, Math.floor((bodyBottom - bodyTop) / lineH));
    const lines = wrapText(m.reply, W - pad * 2, s => ctx.measureText(s).width);
    const pages = Math.max(1, Math.ceil(lines.length / maxLines));
    const page = m.page % pages;
    const visible = lines.slice(page * maxLines, (page + 1) * maxLines);
    ctx.fillStyle = m.replyIsPlaceholder ? C.ink3 : C.ink;
    ctx.textBaseline = 'alphabetic';
    visible.forEach((line, i) => ctx.fillText(line, pad, bodyTop + 38 + i * lineH));
    if (pages > 1) {
      const region = { id: 'page', enabled: true, x: pad + 480, y: footerY, w: 200, h: 64 };
      this.regions.push(region);
      this._button(ctx, region, 'secondary', (m.lang === 'en' ? 'Page ' : '翻页 ') + (page + 1) + '/' + pages);
    }
  }

  dispose() {
    this.mesh.geometry.dispose();
    this.material.dispose();
    this.texture.dispose();
  }
}
