import * as THREE from './vendor/three/three.module.min.js';

export function applyRoomCamera(camera, narrow, azimuthOffset = 0, elevationOffset = 0) {
  const target = new THREE.Vector3(0, 1.35, -0.5);
  const base = new THREE.Vector3(
    narrow ? 4.4 : 6.7,
    narrow ? 4.6 : 5.1,
    narrow ? 13.8 : 11.5,
  ).sub(target);
  const spherical = new THREE.Spherical().setFromVector3(base);
  spherical.theta += azimuthOffset;
  spherical.phi = THREE.MathUtils.clamp(spherical.phi - elevationOffset, 0.2, Math.PI / 2);
  camera.position.copy(target).add(new THREE.Vector3().setFromSpherical(spherical));
  camera.lookAt(target);
}
