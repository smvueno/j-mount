// Draws every J-MOUNT icon from one set of shapes, so the cloud and the J are centred and the edges are clean.
// Run ./make-icons.sh, which also makes every size from it. Alone, to look at a drawing first:
//   osascript -l JavaScript make-icons.js <outDir>
// Design space: 1024 x 1024, y pointing down. The cloud's bounding box is centred on (512, 512).
ObjC.import('AppKit');
const BLUE = [0x25 / 255, 0x63 / 255, 0xEB / 255];
function canvas(size, scale) {
  const rep = $.NSBitmapImageRep.alloc.initWithBitmapDataPlanesPixelsWidePixelsHighBitsPerSampleSamplesPerPixelHasAlphaIsPlanarColorSpaceNameBytesPerRowBitsPerPixel(
    null, size, size, 8, 4, true, false, $.NSDeviceRGBColorSpace, 0, 0);
  const g = $.NSGraphicsContext.graphicsContextWithBitmapImageRep(rep);
  $.NSGraphicsContext.setCurrentContext(g);
  g.shouldAntialias = true; g.imageInterpolation = $.NSImageInterpolationHigh;
  const t = $.NSAffineTransform.transform;
  t.translateXByYBy(0, size); t.scaleXByYBy(size / 1024, -size / 1024);   // y down
  t.translateXByYBy(512, 512); t.scaleBy(scale); t.translateXByYBy(-512, -512); // grow around the centre
  t.concat;
  return { rep, g };
}
function color(c, a) { return $.NSColor.colorWithDeviceRedGreenBlueAlpha(c[0], c[1], c[2], a === undefined ? 1 : a); }
function cloud() {   // three round lobes on a flat bottom, mirrored left/right around x = 512; bounding box 122..902 x 242..782
  const p = $.NSBezierPath.bezierPath;
  p.appendBezierPathWithOvalInRect($.NSMakeRect(122, 432, 350, 350));   // left lobe
  p.appendBezierPathWithOvalInRect($.NSMakeRect(552, 432, 350, 350));   // right lobe (same size)
  p.appendBezierPathWithOvalInRect($.NSMakeRect(282, 242, 460, 460));   // top lobe, centred
  p.appendBezierPathWithRect($.NSMakeRect(297, 607, 430, 175));         // flat bottom between the outer lobes
  p.windingRule = $.NSWindingRuleNonZero;
  return p;
}
function stroke(p) { p.lineWidth = 76; p.lineCapStyle = $.NSLineCapStyleRound; p.lineJoinStyle = $.NSLineJoinStyleRound; return p; }
function letterJ() {
  // Optically centred, not geometrically: the stem carries most of the weight, so the letter's box sits left of centre
  // (cx = middle of the hook's curve). With cx = 512 the J looked pushed to the right.
  const p = $.NSBezierPath.bezierPath, k = 38.66, cx = 472, r = 70, top = 418, mid = 598;
  p.moveToPoint($.NSMakePoint(cx + r, top)); p.lineToPoint($.NSMakePoint(cx + r, mid));
  p.curveToPointControlPoint1ControlPoint2($.NSMakePoint(cx, mid + r), $.NSMakePoint(cx + r, mid + k), $.NSMakePoint(cx + k, mid + r));
  p.curveToPointControlPoint1ControlPoint2($.NSMakePoint(cx - r, mid), $.NSMakePoint(cx - k, mid + r), $.NSMakePoint(cx - r, mid + k));
  return stroke(p);
}
function smallJ() {              // for the one-colour menu and tray icons: the J at 85 %, same middle point
  const p = letterJ(), t = $.NSAffineTransform.transform, f = 0.85;
  t.translateXByYBy(472 + 18, 543); t.scaleBy(f); t.translateXByYBy(-472, -543);   // +18 = about one screen pixel to the right
  p.transformUsingAffineTransform(t); p.lineWidth = 76 * f;
  return p;
}
function arrow(up) {
  const p = $.NSBezierPath.bezierPath, y = v => up ? v : 1126 - v;   // mirrored around y = 563
  p.moveToPoint($.NSMakePoint(512, y(698))); p.lineToPoint($.NSMakePoint(512, y(428)));
  p.moveToPoint($.NSMakePoint(412, y(528))); p.lineToPoint($.NSMakePoint(512, y(428))); p.lineToPoint($.NSMakePoint(612, y(528)));
  return stroke(p);
}
function save(rep, file) {
  $.NSGraphicsContext.setCurrentContext($());
  rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $()).writeToFileAtomically(file, true);
}
function appIcon(file) {
  const c = canvas(1024, 1);
  color(BLUE).set; $.NSBezierPath.bezierPathWithRoundedRectXRadiusYRadius($.NSMakeRect(0, 0, 1024, 1024), 228, 228).fill;
  color([1, 1, 1]).set; cloud().fill;
  color(BLUE).set; letterJ().stroke;
  save(c.rep, file);
}
function mono(file, size, shade, mark) {   // one-colour cloud with the mark cut out; fills the canvas
  const c = canvas(size, 1.26);
  color([shade, shade, shade]).set; cloud().fill;
  c.g.compositingOperation = $.NSCompositingOperationDestinationOut;
  color([0, 0, 0]).set; mark.stroke;
  save(c.rep, file);
}
function run(argv) {
  const out = argv[0];
  const at = (proj, name) => out ? out + '/' + name : proj + '/' + name;
  appIcon(at('src-tauri/icons', 'icon.png'));
  for (const d of ['finder', 'ui']) {
    mono(at(d, 'menuicon-dark.png'), 64, 0, smallJ());
    mono(at(d, 'menuicon-light.png'), 64, 1, smallJ());
  }
  mono(at('src-tauri/icons', 'tray-idle.png'), 44, 0, smallJ());
  mono(at('src-tauri/icons', 'tray-up.png'), 44, 0, arrow(true));
  mono(at('src-tauri/icons', 'tray-down.png'), 44, 0, arrow(false));
  return 'ok';
}
