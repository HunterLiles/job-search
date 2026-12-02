/*
 * Sparse Triangle Background by MGA (galeano)
 * Copyright (c) 2017 MGA (galeano)
 * https://codepen.io/galeano/pen/BdyPJy
 * SPDX-License-Identifier: MIT
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the
 * "Software"), to deal in the Software without restriction, including
 * without limitation the rights to use, copy, modify, merge, publish,
 * distribute, sublicense, and/or sell copies of the Software, and to
 * permit persons to whom the Software is furnished to do so, subject to
 * the following conditions:
 *
 * The above copyright notice and this permission notice shall be included
 * in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
 * OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
 * MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
 * IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
 * CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
 * TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
 * SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

const background = document.getElementById("page-background");
const canvas = background.querySelector("canvas");
const ctx = canvas.getContext("2d");
const heightScale = 0.866;
let canvasWidth, canvasHeight;

function rnd(min, max) {
  return Math.floor(Math.random() * (max - min + 1) + min);
}

function render() {
  ctx.fillStyle = "rgb(246,249,252)";
  ctx.fillRect(0, 0, canvasWidth, canvasHeight);
  ctx.lineWidth = 0;

  var hueStart = rnd(0, 0);
  var triSide = 40;
  var halfSide = triSide / 2;
  var rowHeight = Math.floor(triSide * heightScale);
  var columns = Math.ceil(canvasWidth / triSide) + 1;
  var rows = Math.ceil(canvasHeight / rowHeight);

  var col, row;
  for (row = 0; row < rows; row++) {
    var hue = hueStart + row * 3;

    for (col = 0; col < columns; col++) {
      var x = col * triSide;
      var y = row * rowHeight;
      var clr;

      if (row % 2 != 0) {
        x -= halfSide;
      }

      // upward pointing triangle
      clr = "hsl(" + hue + ", 0%, " + rnd(90, 240) + "%)";
      ctx.fillStyle = clr;
      ctx.strokeStyle = clr;
      ctx.beginPath();
      ctx.moveTo(x, y);
      ctx.lineTo(x + halfSide, y + rowHeight);
      ctx.lineTo(x - halfSide, y + rowHeight);
      ctx.closePath();
      ctx.fill();
      //ctx.stroke(); // needed to fill antialiased gaps on edges

      // downward pointing triangle
      clr = "hsl(" + hue + ", 0%, " + rnd(90, 245) + "%)";
      ctx.fillStyle = clr;
      ctx.strokeStyle = clr;
      ctx.beginPath();
      ctx.moveTo(x, y);
      ctx.lineTo(x + triSide, y);
      ctx.lineTo(x + halfSide, y + rowHeight);
      ctx.closePath();
      ctx.fill();
      //ctx.stroke();
    }
  }
}

function resize_background() {
  canvasWidth = canvas.clientWidth;
  canvasHeight = canvas.clientHeight;
  const scale = window.devicePixelRatio;
  canvas.width = Math.round(canvasWidth * scale);
  canvas.height = Math.round(canvasHeight * scale);
  ctx.scale(scale, scale);
  render();
}

if (ctx) {
  background.hidden = false;
  resize_background();
  window.addEventListener("resize", resize_background);
  document.body.addEventListener("dblclick", render);
}
