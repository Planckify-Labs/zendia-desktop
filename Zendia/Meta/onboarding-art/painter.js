// Runs one fragment shader over a canvas.

const VERTEX = 'attribute vec2 a; void main() { gl_Position = vec4(a, 0., 1.); }', VERTEX_3 = '#version 300 es\nin vec2 a; void main() { gl_Position = vec4(a, 0., 1.); }';

function makePainter(gl, fragment, pictures = {}) {
  const compile = (type, source) => {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader));
    return shader;
  };
  const program = gl.createProgram();
  gl.attachShader(program, compile(gl.VERTEX_SHADER, fragment.startsWith('#version') ? VERTEX_3 : VERTEX));
  gl.attachShader(program, compile(gl.FRAGMENT_SHADER, fragment));
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program));
  const buffer = gl.createBuffer();
  gl.bindAttribLocation(program, 0, 'a');
  const places = {};
  const at = (name) => (places[name] ??= gl.getUniformLocation(program, name));
  return (width, height, values) => {
    gl.viewport(0, 0, width, height);
    gl.useProgram(program);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    const a = gl.getAttribLocation(program, 'a');
    gl.enableVertexAttribArray(a);
    gl.vertexAttribPointer(a, 2, gl.FLOAT, false, 0, 0);
    for (const [name, value] of Object.entries(values)) {
      const place = at(name);
      if (typeof value === 'number') gl.uniform1f(place, value);
      else if (name === 'C') gl.uniform3fv(place, value);
      else gl[`uniform${value.length}f`](place, ...value);
    }
    Object.entries(pictures).forEach(([name, texture], i) => { gl.activeTexture(gl.TEXTURE0 + i); gl.bindTexture(gl.TEXTURE_2D, texture); gl.uniform1i(at(name), i); });
    gl.activeTexture(gl.TEXTURE0);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };
}
