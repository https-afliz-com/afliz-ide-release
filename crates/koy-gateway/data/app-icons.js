// Draws each installed app's icon (as macOS shows it) to <out>/<id>.png. Arguments: <out> id=bundle.id …
ObjC.import('AppKit');
function run(argv) {
  const out = argv[0], size = 64, res = {};
  const ws = $.NSWorkspace.sharedWorkspace;
  for (const pair of argv.slice(1)) {
    const [id, bid] = pair.split('=');
    if (res[id]) continue;
    const url = ws.URLForApplicationWithBundleIdentifier(bid);
    if (!url || url.isNil()) continue;
    const img = ws.iconForFile(url.path);
    img.setSize($.NSMakeSize(size, size));
    const rep = $.NSBitmapImageRep.alloc.initWithBitmapDataPlanesPixelsWidePixelsHighBitsPerSampleSamplesPerPixelHasAlphaIsPlanarColorSpaceNameBytesPerRowBitsPerPixel(null, size * 2, size * 2, 8, 4, true, false, $.NSDeviceRGBColorSpace, 0, 0);
    rep.setSize($.NSMakeSize(size, size));
    $.NSGraphicsContext.saveGraphicsState;
    $.NSGraphicsContext.setCurrentContext($.NSGraphicsContext.graphicsContextWithBitmapImageRep(rep));
    img.drawInRectFromRectOperationFraction($.NSMakeRect(0, 0, size, size), $.NSZeroRect, $.NSCompositingOperationCopy, 1.0);
    $.NSGraphicsContext.restoreGraphicsState;
    const png = rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $());
    const file = out + '/' + id + '.png';
    png.writeToFileAtomically(file, true);
    res[id] = file;
  }
  return JSON.stringify(res);
}
