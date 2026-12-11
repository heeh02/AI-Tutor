import * as THREE from './vendor/three/three.module.min.js';
import { GLTFLoader } from './vendor/three/GLTFLoader.js';

export async function loadWhaleModel(signal, isCurrent) {
  const response = await fetch('/assets/whale-child.glb', { signal });
  if (!response.ok) throw new Error(`Whale GLB returned HTTP ${response.status}`);
  const bytes = await response.arrayBuffer();
  if (!isCurrent()) return;
  const gltf = await new GLTFLoader().parseAsync(bytes, '/assets/');
  return gltf.scene;
}

export async function loadWhaleTexture(url, materials, signal, isCurrent, root, replaced, onReady, onError) {
  // Fetch with the same per-mount cancellation as the GLB. Decode through
  // Three's regular image loader so the pinned textures keep their UV layout.
  let blobUrl, texture;
  try {
    if (!isCurrent()) return;
    const response = await fetch(url, { signal });
    if (!response.ok) throw new Error(`Whale texture returned HTTP ${response.status}`);
    const blob = await response.blob();
    if (!isCurrent()) return;
    blobUrl = URL.createObjectURL(blob);
    texture = await new THREE.TextureLoader().loadAsync(blobUrl);
    if (!isCurrent()) return;
    const installed = new Set();
    root.traverse(object => {
      if (object.isMesh) for (const material of [].concat(object.material ?? [])) {
        if (materials.has(material)) installed.add(material);
      }
    });
    if (!installed.size) return;
    texture.colorSpace = THREE.SRGBColorSpace;
    texture.flipY = false;
    texture.anisotropy = 4;
    for (const material of installed) {
      // The GLB may already own an embedded base-colour map.
      if (material.map) replaced.add(material.map);
      material.map = texture;
      material.needsUpdate = true;
    }
    texture = null; // The current model owns the assigned map.
    onReady();
  } catch (error) {
    if (isCurrent()) onError(error);
  } finally {
    if (texture) texture.dispose();
    if (blobUrl) URL.revokeObjectURL(blobUrl);
  }
}

export function disposeModel(root, textures = new Set()) {
  const geometries = new Set();
  const materials = new Set();
  const skeletons = new Set();
  root.traverse(object => {
    object.shadow?.dispose();
    if (object.skeleton) skeletons.add(object.skeleton);
    if (object.geometry) geometries.add(object.geometry);
    if (object.material) for (const material of Array.isArray(object.material) ? object.material : [object.material]) materials.add(material);
  });
  for (const material of materials) {
    for (const value of Object.values(material)) if (value?.isTexture) textures.add(value);
    material.dispose();
  }
  // GLTFLoader may decode embedded images as ImageBitmap, whose native
  // pixels are owned independently of the Three.js texture/GPU allocation.
  const bitmaps = new Set();
  for (const texture of textures) {
    if (texture.image?.close) bitmaps.add(texture.image);
    texture.dispose();
  }
  for (const bitmap of bitmaps) bitmap.close();
  for (const skeleton of skeletons) skeleton.dispose();
  for (const geometry of geometries) geometry.dispose();
}
