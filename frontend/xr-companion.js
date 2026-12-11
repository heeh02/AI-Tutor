// Presentation of the installed whale model. A greeting only changes this local room.
import * as THREE from './vendor/three/three.module.min.js';
import { disposeModel, loadWhaleModel, loadWhaleTexture } from './companion-whale-assets.js';

export class XrCompanion {
  constructor(reducedMotion) {
    this.reducedMotion = reducedMotion;
    this.root = new THREE.Group();
    this.body = new THREE.Group();
    this.root.add(this.body);
    this.hitbox = new THREE.Mesh(new THREE.BoxGeometry(.8, 1.2, .65), new THREE.MeshBasicMaterial({ visible: false }));
    this.hitbox.position.y = .6;
    this.root.add(this.hitbox);
    this.request = new AbortController();
    this.replaced = new Set();
    this.greeting = 0;
  }

  async load() {
    const signal = this.request.signal;
    const current = () => !signal.aborted;
    const model = await loadWhaleModel(signal, current);
    if (!current()) { if (model) disposeModel(model); return; }
    this.body.add(model);
    const bounds = new THREE.Box3().setFromObject(model);
    const center = bounds.getCenter(new THREE.Vector3());
    const height = bounds.max.y - bounds.min.y;
    if (!Number.isFinite(height) || height <= 0 || ![center.x, center.z, bounds.min.y].every(Number.isFinite)) {
      throw new Error('Invalid companion geometry');
    }
    const scale = 1.2 / height;
    model.scale.setScalar(scale);
    model.position.set(-center.x * scale, -bounds.min.y * scale, -center.z * scale);
    const textures = new Map([
      ['GLTF_MAT_C02_Skin_Full', { file: 'whale-full.png', materials: new Set() }],
      ['GLTF_MAT_C02_Projected_Lips', { file: 'whale-lips.png', materials: new Set() }],
    ]);
    for (const mesh of model.getObjectsByProperty('isMesh', true)) {
      for (const material of [].concat(mesh.material ?? [])) textures.get(material.name)?.materials.add(material);
    }
    await Promise.all([...textures.values()].filter(item => item.materials.size).map(({ file, materials }) =>
      loadWhaleTexture('/assets/' + file, materials, signal, current, model, this.replaced,
        () => {}, error => { throw error; })));
  }

  placeAt(feet, head) {
    this.root.position.copy(feet);
    this.root.lookAt(head.x, feet.y, head.z);
  }

  greet() { if (!this.reducedMotion) this.greeting = 1; }

  update(dt) {
    this.greeting = Math.max(0, this.greeting - dt);
    this.body.rotation.z = Math.sin(this.greeting * Math.PI * 2) * .12 * this.greeting;
  }

  dispose() {
    this.request.abort();
    disposeModel(this.root, this.replaced);
  }
}
