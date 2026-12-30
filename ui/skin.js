'use strict'
// Player preview: a small WebGL renderer for Minecraft skins and capes.

const PARTS = slim => {
  const a = slim ? 3 : 4
  //     name, size, texture, outer layer, joint, offset from joint
  return [['head', [8, 8, 8], [0, 0], [32, 0], [0, 24, 0], [0, 4, 0]], ['body', [8, 12, 4], [16, 16], [16, 32], [0, 12, 0], [0, 6, 0]],
    ['armR', [a, 12, 4], [40, 16], [40, 32], [-4 - a / 2, 22, 0], [0, -4, 0]], ['armL', [a, 12, 4], [32, 48], [48, 48], [4 + a / 2, 22, 0], [0, -4, 0]],
    ['legR', [4, 12, 4], [0, 16], [0, 32], [-2, 12, 0], [0, -6, 0]], ['legL', [4, 12, 4], [16, 48], [0, 48], [2, 12, 0], [0, -6, 0]]]
}
/** Vertices of one box: position, normal, texture coordinate. */
function boxMesh([w, h, d], [u, v], [ox, oy, oz], grow, tw, th) {
  const x = w / 2 + grow, y = h / 2 + grow, z = d / 2 + grow, out = []
  const faceOf = (tl, tr, br, bl, n, tu, tv, fw, fh) => {
    const c = [[tl, tu, tv], [tr, tu + fw, tv], [br, tu + fw, tv + fh], [bl, tu, tv + fh]]
    for (const i of [0, 1, 2, 0, 2, 3]) out.push(c[i][0][0] + ox, c[i][0][1] + oy, c[i][0][2] + oz, ...n, c[i][1] / tw, c[i][2] / th)
  }
  faceOf([-x, y, z], [x, y, z], [x, -y, z], [-x, -y, z], [0, 0, 1], u + d, v + d, w, h)
  faceOf([x, y, -z], [-x, y, -z], [-x, -y, -z], [x, -y, -z], [0, 0, -1], u + 2 * d + w, v + d, w, h)
  faceOf([-x, y, -z], [-x, y, z], [-x, -y, z], [-x, -y, -z], [-1, 0, 0], u, v + d, d, h)
  faceOf([x, y, z], [x, y, -z], [x, -y, -z], [x, -y, z], [1, 0, 0], u + d + w, v + d, d, h)
  faceOf([-x, y, -z], [x, y, -z], [x, y, z], [-x, y, z], [0, 1, 0], u + d, v, w, d)
  faceOf([-x, -y, -z], [x, -y, -z], [x, -y, z], [-x, -y, z], [0, -1, 0], u + d + w, v, w, d)
  return out
}
const M = {
  mul: (a, b) => { const o = new Float32Array(16); for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) for (let k = 0; k < 4; k++) o[c * 4 + r] += a[k * 4 + r] * b[c * 4 + k]; return o },
  move: (x, y, z) => new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, y, z, 1]),
  rx: a => { const c = Math.cos(a), s = Math.sin(a); return new Float32Array([1, 0, 0, 0, 0, c, s, 0, 0, -s, c, 0, 0, 0, 0, 1]) },
  ry: a => { const c = Math.cos(a), s = Math.sin(a); return new Float32Array([c, 0, -s, 0, 0, 1, 0, 0, s, 0, c, 0, 0, 0, 0, 1]) },
  rz: a => { const c = Math.cos(a), s = Math.sin(a); return new Float32Array([c, s, 0, 0, -s, c, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]) },
  view: (f, aspect) => new Float32Array([f / aspect, 0, 0, 0, 0, f, 0, 0, 0, 0, -1.02, -1, 0, 0, -20.2, 0])
}
const loadImage = src => new Promise((ok, no) => { const i = new Image(); i.onload = () => ok(i); i.onerror = no; i.src = src })
/** Old 64×32 skins have one arm and leg; the other side is mirrored like Minecraft does it. */
function modernSkin(img) {
  const c = document.createElement('canvas'), g = c.getContext('2d', { willReadFrequently: true })
  c.width = c.height = 64
  if (img) g.drawImage(img, 0, 0)
  else { g.fillStyle = '#b98e6f'; g.fillRect(0, 0, 32, 16); g.fillStyle = '#4a6fd6'; g.fillRect(16, 16, 40, 16); g.fillRect(32, 48, 16, 16); g.fillStyle = '#39415a'; g.fillRect(0, 16, 16, 16); g.fillRect(16, 48, 16, 16); g.fillStyle = '#3b2a20'; g.fillRect(8, 0, 8, 8); g.fillRect(0, 8, 32, 2); g.fillStyle = '#fff'; g.fillRect(9, 12, 2, 1); g.fillRect(13, 12, 2, 1); g.fillStyle = '#2b4bb0'; g.fillRect(10, 12, 1, 1); g.fillRect(13, 12, 1, 1) }
  if (img && img.height === 32) {
    const flip = (sx, sy, w, h, dx, dy) => { g.save(); g.translate(dx + w, dy); g.scale(-1, 1); g.drawImage(img, sx, sy, w, h, 0, 0, w, h); g.restore() }
    for (const [sx, dx] of [[0, 16], [40, 32]]) {
      flip(sx + 4, 16, 4, 4, dx + 4, 48); flip(sx + 8, 16, 4, 4, dx + 8, 48)
      flip(sx, 20, 4, 12, dx + 8, 52); flip(sx + 4, 20, 4, 12, dx + 4, 52); flip(sx + 8, 20, 4, 12, dx, 52); flip(sx + 12, 20, 4, 12, dx + 12, 52)
    }
  }
  return c
}
/** Slim skins leave the last arm columns transparent. */
async function isSlim(src) {
  try {
    const i = await loadImage(src)
    if (i.height !== 64) return false
    return modernSkin(i).getContext('2d').getImageData(54, 20, 2, 12).data.every((v, k) => k % 4 !== 3 || v === 0)
  } catch { return false }
}

function skinView(canvas) {
  const gl = canvas.getContext('webgl', { alpha: true, antialias: true, premultipliedAlpha: true })
  if (!gl) return null
  const shader = (type, src) => { const s = gl.createShader(type); gl.shaderSource(s, src); gl.compileShader(s); return s }
  const prog = gl.createProgram()
  gl.attachShader(prog, shader(gl.VERTEX_SHADER, `attribute vec3 p,n;attribute vec2 t;uniform mat4 m,w,v;varying vec3 N,P;varying vec2 T;varying float H;
    void main(){vec4 q=m*vec4(p,1.);mat4 r=w*m;P=(w*q).xyz;H=q.y;N=mat3(r[0].xyz,r[1].xyz,r[2].xyz)*n;T=t;gl_Position=v*vec4(P,1.);}`))
  gl.attachShader(prog, shader(gl.FRAGMENT_SHADER, `precision mediump float;varying vec3 N,P;varying vec2 T;varying float H;uniform sampler2D s;uniform float shadow;
    void main(){
      if(shadow>.5){float d=length(T-.5)*2.;gl_FragColor=vec4(0.,0.,0.,.42*pow(max(0.,1.-d),1.6));return;}
      vec4 c=texture2D(s,T);if(c.a<.1)discard;
      vec3 n=normalize(gl_FrontFacing?N:-N),e=normalize(vec3(0.,0.,62.)-P),l=normalize(vec3(-.55,.75,.8)),f=normalize(vec3(.9,.1,.35));
      vec3 base=pow(c.rgb,vec3(2.2));
      vec3 light=mix(vec3(.16,.17,.22),vec3(.42,.46,.55),n.y*.5+.5)+vec3(1.02,.97,.9)*max(dot(n,l),0.)+vec3(.12,.16,.26)*max(dot(n,f),0.);
      light*=mix(.72,1.,smoothstep(0.,16.,H));
      float spec=pow(max(dot(n,normalize(l+e)),0.),28.)*.1,rim=pow(1.-max(dot(n,e),0.),3.)*.18;
      gl_FragColor=vec4(pow(base*light+spec+rim*vec3(.55,.7,1.),vec3(1./2.2)),1.);}`))
  gl.linkProgram(prog)
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) return null
  gl.useProgram(prog)
  const U = Object.fromEntries(['m', 'w', 'v', 'shadow'].map(k => [k, gl.getUniformLocation(prog, k)]))
  const buf = gl.createBuffer()
  gl.bindBuffer(gl.ARRAY_BUFFER, buf)
  for (const [k, n, o] of [['p', 3, 0], ['n', 3, 12], ['t', 2, 24]]) { const a = gl.getAttribLocation(prog, k); gl.enableVertexAttribArray(a); gl.vertexAttribPointer(a, n, gl.FLOAT, false, 32, o) }
  gl.enable(gl.DEPTH_TEST)
  gl.frontFace(gl.CW)
  gl.enable(gl.BLEND)
  gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA)
  const texture = src => {
    const t = gl.createTexture()
    gl.bindTexture(gl.TEXTURE_2D, t)
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, src)
    for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.NEAREST], [gl.TEXTURE_MAG_FILTER, gl.NEAREST], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v)
    return t
  }
  let skinTex = texture(modernSkin()), capeTex = null, meshes = [], slim = false, layer = true, walking = !matchMedia('(prefers-reduced-motion: reduce)').matches && S.settings.animations, yaw = -.45, pitch = .08, time = 0, last = 0, frame = 0, stopped = false, turn = 0
  const build = () => {
    const data = [], add = (name, v) => { meshes.push({ name, from: data.length / 8, count: v.length / 8 }); data.push(...v) }
    meshes = []
    for (const [name, size, uv, uv2, , off] of PARTS(slim)) { add(name, boxMesh(size, uv, off, 0, 64, 64)); add(name + '+', boxMesh(size, uv2, off, name === 'head' ? .5 : .28, 64, 64)) }
    add('cape', boxMesh([10, 16, 1], [0, 0], [0, -8, 0], 0, 64, 32))
    const g = 15
    add('shadow', [[-g, -g, 0, 0], [g, -g, 1, 0], [g, g, 1, 1], [-g, -g, 0, 0], [g, g, 1, 1], [-g, g, 0, 1]].flatMap(([x, z, u, v]) => [x, .02, z, 0, 1, 0, u, v]))
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(data), gl.STATIC_DRAW)
    kick()
  }
  const draw = now => {
    frame = 0
    if (stopped) return
    const dt = Math.min(.05, (now - last) / 1000 || 0)
    last = now
    if (walking) time += dt
    const ratio = Math.min(devicePixelRatio, 2), w = Math.round(canvas.clientWidth * ratio), h = Math.round(canvas.clientHeight * ratio)
    if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h }
    gl.viewport(0, 0, w, h)
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT)
    const world = M.mul(M.rx(pitch), M.mul(M.ry(yaw), M.move(0, -16.5, 0)))
    gl.uniformMatrix4fv(U.w, false, world)
    gl.uniformMatrix4fv(U.v, false, M.mul(M.view(2.9, w / h || 1), M.move(0, 0, -62)))
    const swing = Math.sin(time * 5) * .55 * (walking ? 1 : 0), breathe = Math.sin(time * 1.8) * .03
    const pose = { head: M.ry(Math.sin(time * .7) * .12), armR: M.mul(M.rx(swing), M.rz(-.06 - breathe)), armL: M.mul(M.rx(-swing), M.rz(.06 + breathe)), legR: M.rx(-swing), legL: M.rx(swing) }
    const paint = (name, model) => { const m = meshes.find(x => x.name === name); gl.uniformMatrix4fv(U.m, false, model); gl.drawArrays(gl.TRIANGLES, m.from, m.count) }
    gl.uniform1f(U.shadow, 1)
    gl.depthMask(false)
    paint('shadow', M.move(0, 0, 0))
    gl.depthMask(true)
    gl.uniform1f(U.shadow, 0)
    gl.bindTexture(gl.TEXTURE_2D, skinTex)
    for (const suffix of layer ? ['', '+'] : ['']) for (const [name, , , , joint] of PARTS(slim)) paint(name + suffix, M.mul(M.move(...joint), pose[name] || M.move(0, 0, 0)))
    if (capeTex) {
      gl.bindTexture(gl.TEXTURE_2D, capeTex)
      // The outside of a cape is its texture front, so it is turned to the back.
      paint('cape', M.mul(M.move(0, 24, -2.6), M.mul(M.ry(Math.PI), M.rx(-(.12 + Math.abs(swing) * .35 + breathe)))))
    }
    if (walking) kick()
  }
  // Stops drawing while the launcher is in the background; focus starts it again.
  const kick = () => { if (!frame && !stopped && !document.documentElement.classList.contains('idle')) frame = requestAnimationFrame(draw) }
  let drag = null
  canvas.onpointerdown = e => { drag = [e.clientX, e.clientY]; canvas.setPointerCapture(e.pointerId) }
  canvas.onpointermove = e => { if (!drag) return; yaw += (e.clientX - drag[0]) * .011; pitch = Math.max(-.6, Math.min(.7, pitch + (e.clientY - drag[1]) * .008)); drag = [e.clientX, e.clientY]; kick() }
  canvas.onpointerup = canvas.onpointercancel = () => { drag = null }
  canvas.onkeydown = e => { const d = { ArrowLeft: [-.2, 0], ArrowRight: [.2, 0], ArrowUp: [0, -.12], ArrowDown: [0, .12] }[e.key]; if (d) { e.preventDefault(); yaw += d[0]; pitch = Math.max(-.6, Math.min(.7, pitch + d[1])); kick() } }
  const focus = () => setTimeout(kick, 30), resize = new ResizeObserver(() => kick())
  addEventListener('focus', focus)
  resize.observe(canvas)
  build()
  return {
    async skin(src, s) {
      const my = ++turn
      const i = src ? await loadImage(src).catch(() => null) : null
      if (stopped || my !== turn) return
      gl.deleteTexture(skinTex)
      skinTex = texture(modernSkin(i))
      slim = s
      build()
    },
    async cape(src) {
      const i = src ? await loadImage(src).catch(() => null) : null
      if (stopped) return
      if (capeTex) gl.deleteTexture(capeTex)
      capeTex = i ? texture(i) : null
      kick()
    },
    model(s) { slim = s; build() },
    walk(v) { walking = v; kick() },
    layer(v) { layer = v; kick() },
    stop() { stopped = true; cancelAnimationFrame(frame); resize.disconnect(); removeEventListener('focus', focus); gl.getExtension('WEBGL_lose_context')?.loseContext() }
  }
}
