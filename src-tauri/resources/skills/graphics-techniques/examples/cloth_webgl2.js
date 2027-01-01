// Cloth in plain WebGL2, with no library: only webgl2.js beside it. It runs on the CPU. Method:
// XPBD with small steps (Macklin et al., "XPBD", 2016, and "Small Steps in Physics Simulation",
// 2019). The same solver as cloth.js. It can't blow up, and its stiffness doesn't change with
// the frame rate.
//
//   const cloth = new Cloth(world, { width: 3, height: 2, cols: 48, rows: 32, color: rgb(0xb3262a) });
//   cloth.place((u, v) => [u * 3, 4 - v * 2, 0]);    // u, v from 0 to 1
//   cloth.pin(0); cloth.pin(cloth.cols - 1);         // the top corners
//   each frame:  cloth.update(deltaSeconds, { wind: [4, 0, 1], spheres: [{ center: [0, 1, 0], radius: 0.5 }], floor: 0 });
//
// Units: metres, kilograms, seconds. Compliance is the inverse of stiffness, in m/N:
// 0 can't stretch. Particle (col, row) has the index row * cols + col.

// Math.hypot is several times slower than this, and it runs for every particle.
const len = (x, y, z) => Math.sqrt(x * x + y * y + z * z);

export class Cloth {
  constructor(world, options = {}) {
    const o = { width: 2, height: 2, cols: 40, rows: 40, density: 0.2, stretch: 1e-7, shear: 1e-5, bend: 1e-3,
      substeps: 12, damping: 0.3, friction: 0.4, thickness: 0.01, selfCollision: false, gravity: -9.81, color: [0.43, 0.03, 0.03], ...options };
    this.options = o;
    const { cols, rows } = o, n = cols * rows;
    this.cols = cols;
    this.rows = rows;
    this.count = n;
    this.x = new Float32Array(3 * n);        // positions
    this.prev = new Float32Array(3 * n);
    this.v = new Float32Array(3 * n);
    this.w = new Float32Array(n).fill(n / (o.density * o.width * o.height)); // 1 / mass
    this.left = 0;
    this.time = 0;

    const index = [], uv = [];
    for (let r = 0; r < rows; r++)
      for (let c = 0; c < cols; c++) {
        uv.push(c / (cols - 1), 1 - r / (rows - 1));
        if (r + 1 < rows && c + 1 < cols) {
          const a = r * cols + c, b = a + 1, d = a + cols, e = d + 1;
          // Diagonals alternate. All one way, the cloth would fold more easily that way.
          if ((r + c) % 2) index.push(a, d, b, b, d, e);
          else index.push(a, d, e, a, e, b);
        }
      }
    this.triangles = new Uint32Array(index);

    // Links: neighbours hold the size, diagonals hold the shape, and every second
    // particle resists folding.
    const dx = o.width / (cols - 1), dy = o.height / (rows - 1), links = [];
    const add = (c0, r0, c1, r1, compliance) => {
      if (c1 < 0 || c1 >= cols || r1 >= rows) return;
      links.push([r0 * cols + c0, r1 * cols + c1, Math.hypot((c1 - c0) * dx, (r1 - r0) * dy), compliance]);
    };
    for (const [dc, dr, k] of [[1, 0, o.stretch], [0, 1, o.stretch], [1, 1, o.shear], [-1, 1, o.shear], [2, 0, o.bend], [0, 2, o.bend]])
      for (let r = 0; r < rows; r++) for (let c = 0; c < cols; c++) add(c, r, c + dc, r + dr, k);
    this.linkEnds = new Uint32Array(links.flatMap((l) => [l[0], l[1]]));
    this.linkRest = new Float32Array(links.map((l) => l[2]));
    this.linkCompliance = new Float32Array(links.map((l) => l[3]));

    this.normals = new Float32Array(3 * n);
    this.mesh = world.add({ positions: this.x, normals: this.normals, colors: Array.from({ length: n }, () => o.color).flat(), indices: index });
    this.place((u, v) => [(u - 0.5) * o.width, 2 - v * o.height, 0]);
    if (o.selfCollision) {
      // Particles closer than this push apart. Wider than the grid spacing, it would fight the links.
      this.gap = Math.min(dx, dy) * 0.9;
      this.cellStart = new Int32Array(2 * n + 1);
      this.cellItems = new Int32Array(n);
      this.near = [];
    }
  }

  /** Put every particle at place(u, v), at rest. Distances should match width and height. */
  place(fn) {
    for (let r = 0; r < this.rows; r++)
      for (let c = 0; c < this.cols; c++) this.x.set(fn(c / (this.cols - 1), r / (this.rows - 1)), 3 * (r * this.cols + c));
    this.prev.set(this.x);
    this.v.fill(0);
    this.#refresh();
  }

  /** Hold a particle where it is, or at a position. Call again each frame to carry it. */
  pin(i, position = null) {
    this.w[i] = 0;
    this.v.fill(0, 3 * i, 3 * i + 3);
    if (position) this.x.set(position, 3 * i);
  }

  unpin(i) { this.w[i] = this.count / (this.options.density * this.options.width * this.options.height); }

  update(dt, world = {}) {
    // Always the same step length, whatever the frame rate. After a long pause it
    // drops time instead of catching up, which would take longer still.
    const step = 1 / 60;
    this.left = Math.min(this.left + dt, 4 * step);
    if (this.left < step) return;
    while (this.left >= step) {
      this.left -= step;
      if (this.options.selfCollision) this.#nearby(step);
      const h = step / this.options.substeps;
      for (let s = 0; s < this.options.substeps; s++) this.#substep(h, world);
    }
    this.#refresh();
  }

  #substep(h, { wind = null, spheres = [], floor = null }) {
    const { x, prev, v, w, count } = this, o = this.options;
    this.time += h;
    if (wind) this.#wind(h, wind);
    const keep = Math.exp(-o.damping * h), vmax = o.selfCollision ? (0.3 * this.gap) / h : Infinity;
    for (let i = 0; i < count; i++) {
      if (w[i] === 0) continue;
      const a = 3 * i;
      v[a] *= keep; v[a + 1] = v[a + 1] * keep + o.gravity * h; v[a + 2] *= keep;
      const speed = len(v[a], v[a + 1], v[a + 2]);
      if (speed > vmax) for (let k = 0; k < 3; k++) v[a + k] *= vmax / speed;
      for (let k = 0; k < 3; k++) { prev[a + k] = x[a + k]; x[a + k] += v[a + k] * h; }
    }
    this.#links(h);
    if (o.selfCollision) this.#self();
    for (const s of spheres) this.#sphere(s.center, s.radius + o.thickness);
    if (floor !== null) this.#floor(floor + o.thickness);
    for (let i = 0; i < count; i++) {
      if (w[i] === 0) continue;
      for (let a = 3 * i; a < 3 * i + 3; a++) v[a] = (x[a] - prev[a]) / h;
    }
  }

  // One pass over the links. Many short steps with one pass each hold better than one
  // step with many passes, for the same work.
  #links(h) {
    const { x, w, linkEnds: ends, linkRest: rest, linkCompliance: soft } = this;
    for (let l = 0; l < rest.length; l++) {
      const i = ends[2 * l], j = ends[2 * l + 1], wi = w[i], wj = w[j], a = 3 * i, b = 3 * j;
      const dx = x[a] - x[b], dy = x[a + 1] - x[b + 1], dz = x[a + 2] - x[b + 2];
      const d = Math.sqrt(dx * dx + dy * dy + dz * dz), total = wi + wj + soft[l] / (h * h);
      if (d < 1e-9 || wi + wj === 0) continue;
      const s = (rest[l] - d) / (d * total);
      x[a] += wi * s * dx; x[a + 1] += wi * s * dy; x[a + 2] += wi * s * dz;
      x[b] -= wj * s * dx; x[b + 1] -= wj * s * dy; x[b + 2] -= wj * s * dz;
    }
  }

  // Air pushes on each triangle along its normal, by how much of it faces the moving
  // air. The same push on every particle would only swing the cloth, never ripple it.
  #wind(h, wind) {
    const { x, v, w, triangles: t, time } = this;
    for (let k = 0; k < t.length; k += 3) {
      const a = 3 * t[k], b = 3 * t[k + 1], c = 3 * t[k + 2];
      const e1x = x[b] - x[a], e1y = x[b + 1] - x[a + 1], e1z = x[b + 2] - x[a + 2];
      const e2x = x[c] - x[a], e2y = x[c + 1] - x[a + 1], e2z = x[c + 2] - x[a + 2];
      const nx = e1y * e2z - e1z * e2y, ny = e1z * e2x - e1x * e2z, nz = e1x * e2y - e1y * e2x;
      const twice = len(nx, ny, nz);
      if (twice < 1e-12) continue;
      const gust = 1 + 0.35 * Math.sin(time * 2.1 + x[a] * 1.3 + x[a + 1] * 0.7) + 0.25 * Math.sin(time * 5.3 - x[a] * 2.9 + x[a + 2] * 2.1);
      const ux = wind[0] * gust - (v[a] + v[b] + v[c]) / 3, uy = wind[1] * gust - (v[a + 1] + v[b + 1] + v[c + 1]) / 3,
        uz = wind[2] * gust - (v[a + 2] + v[b + 2] + v[c + 2]) / 3;
      // 1/2 * air density * area * speed * (facing share), a third to each corner.
      const f = ((0.5 * 1.2 * 0.5 * len(ux, uy, uz) * (ux * nx + uy * ny + uz * nz)) / twice / 3) * h;
      for (const p of [t[k], t[k + 1], t[k + 2]]) {
        v[3 * p] += f * nx * w[p]; v[3 * p + 1] += f * ny * w[p]; v[3 * p + 2] += f * nz * w[p];
      }
    }
  }

  // Move a particle out along a unit normal, and take away sliding, up to the friction.
  #contact(a, nx, ny, nz, depth) {
    const { x, prev } = this;
    x[a] += nx * depth; x[a + 1] += ny * depth; x[a + 2] += nz * depth;
    let sx = x[a] - prev[a], sy = x[a + 1] - prev[a + 1], sz = x[a + 2] - prev[a + 2];
    const along = sx * nx + sy * ny + sz * nz;
    sx -= along * nx; sy -= along * ny; sz -= along * nz;
    const slide = len(sx, sy, sz);
    if (slide < 1e-9) return;
    const f = Math.min(1, (this.options.friction * depth) / slide);
    x[a] -= sx * f; x[a + 1] -= sy * f; x[a + 2] -= sz * f;
  }

  #sphere(c, radius) {
    const { x, w, count } = this;
    for (let i = 0; i < count; i++) {
      const a = 3 * i, dx = x[a] - c[0], dy = x[a + 1] - c[1], dz = x[a + 2] - c[2], d = len(dx, dy, dz);
      if (w[i] !== 0 && d < radius && d > 1e-9) this.#contact(a, dx / d, dy / d, dz / d, radius - d);
    }
  }

  #floor(y) {
    for (let i = 0; i < this.count; i++)
      if (this.w[i] !== 0 && this.x[3 * i + 1] < y) this.#contact(3 * i, 0, 1, 0, y - this.x[3 * i + 1]);
  }

  #cell(ix, iy, iz) { return Math.abs((ix * 92837111) ^ (iy * 689287499) ^ (iz * 283923481)) % (2 * this.count); }

  // Pairs that could touch during this step, found once with a hashed grid: those within
  // the gap, plus as far as two particles can close in on each other in that time.
  #nearby(step) {
    const { x, v, w, count, cellStart: start, cellItems: items, near } = this;
    let mx = 0, my = 0, mz = 0, fastest = 0;
    for (let a = 0; a < 3 * count; a += 3) { mx += v[a] / count; my += v[a + 1] / count; mz += v[a + 2] / count; }
    for (let a = 0; a < 3 * count; a += 3) fastest = Math.max(fastest, len(v[a] - mx, v[a + 1] - my, v[a + 2] - mz));
    const reach = this.gap + Math.min(2 * fastest * step, 2 * this.gap), at = (i) => Math.floor(x[i] / reach);
    start.fill(0);
    for (let i = 0; i < count; i++) start[this.#cell(at(3 * i), at(3 * i + 1), at(3 * i + 2))]++;
    for (let c = 1; c < start.length; c++) start[c] += start[c - 1];
    for (let i = 0; i < count; i++) items[--start[this.#cell(at(3 * i), at(3 * i + 1), at(3 * i + 2))]] = i;
    near.length = 0;
    for (let i = 0; i < count; i++) {
      const a = 3 * i, cx = at(a), cy = at(a + 1), cz = at(a + 2);
      for (let ix = cx - 1; ix <= cx + 1; ix++) for (let iy = cy - 1; iy <= cy + 1; iy++) for (let iz = cz - 1; iz <= cz + 1; iz++) {
        const cell = this.#cell(ix, iy, iz);
        for (let q = start[cell]; q < start[cell + 1]; q++) {
          const j = items[q], b = 3 * j;
          if (j > i && w[i] + w[j] > 0 && len(x[a] - x[b], x[a + 1] - x[b + 1], x[a + 2] - x[b + 2]) < reach) near.push(a, b);
        }
      }
    }
  }

  #self() {
    const { x, w, gap, near } = this;
    for (let n = 0; n < near.length; n += 2) {
      const a = near[n], b = near[n + 1];
      const dx = x[a] - x[b], dy = x[a + 1] - x[b + 1], dz = x[a + 2] - x[b + 2], d2 = dx * dx + dy * dy + dz * dz;
      if (d2 >= gap * gap || d2 < 1e-12) continue;
      const wi = w[a / 3], wj = w[b / 3], d = Math.sqrt(d2), s = (gap - d) / (d * (wi + wj));
      x[a] += wi * s * dx; x[a + 1] += wi * s * dy; x[a + 2] += wi * s * dz;
      x[b] -= wj * s * dx; x[b + 1] -= wj * s * dy; x[b + 2] -= wj * s * dz;
    }
  }

  // Smooth normals, then both on the GPU.
  #refresh() {
    const { x, normals, triangles: t } = this;
    normals.fill(0);
    for (let k = 0; k < t.length; k += 3) {
      const a = 3 * t[k], b = 3 * t[k + 1], c = 3 * t[k + 2];
      const e1x = x[b] - x[a], e1y = x[b + 1] - x[a + 1], e1z = x[b + 2] - x[a + 2];
      const e2x = x[c] - x[a], e2y = x[c + 1] - x[a + 1], e2z = x[c + 2] - x[a + 2];
      const nx = e1y * e2z - e1z * e2y, ny = e1z * e2x - e1x * e2z, nz = e1x * e2y - e1y * e2x;
      for (const p of [a, b, c]) { normals[p] += nx; normals[p + 1] += ny; normals[p + 2] += nz; }
    }
    this.mesh.update('positions', x);
    this.mesh.update('normals', normals);
  }
}
