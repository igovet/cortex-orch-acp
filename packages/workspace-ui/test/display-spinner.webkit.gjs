// Called by the display driver in a private Xvfb, with an ephemeral WebKit context.
imports.gi.versions.Gtk = "3.0";
imports.gi.versions.GdkX11 = "3.0";
imports.gi.versions.WebKit2 = "4.1";
const { Gtk, Gdk, GdkX11, GLib, WebKit2 } = imports.gi;

Gtk.init(null);
const display = Gdk.Display.get_default();
if (!(display instanceof GdkX11.X11Display) || display.get_name() !== GLib.getenv("DISPLAY")) {
  throw Error("WebKit requires the launcher's private X11 display");
}
const window = new Gtk.Window({ default_width: 1280, default_height: 920, decorated: false });
const view = WebKit2.WebView.new_with_context(WebKit2.WebContext.new_ephemeral());
window.add(view);
window.show_all();
const wait = ms => new Promise(resolve => {
  GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => { resolve(); return GLib.SOURCE_REMOVE; });
});
const evaluate = expression => new Promise((resolve, reject) => {
  view.evaluate_javascript(expression, -1, null, null, null, (web, result) => {
    try { resolve(JSON.parse(web.evaluate_javascript_finish(result).to_json(0))); }
    catch (error) { reject(error); }
  });
});
const snapshot = clip => {
  const origin = window.get_window().get_origin();
  const translation = view.translate_coordinates(window, 0, 0);
  const [windowX, windowY] = origin.slice(-2);
  const [viewX, viewY] = translation.slice(-2);
  if (![windowX, windowY, viewX, viewY].every(Number.isFinite)) {
    throw Error(`Invalid private window position: ${JSON.stringify({ origin, translation })}`);
  }
  const pixels = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(),
    windowX + viewX + clip.x, windowY + viewY + clip.y, 20, 20);
  if (!pixels) throw Error("Could not capture the private WebKit window");
  return { bytes: Uint8Array.from(pixels.get_pixels()), row: pixels.get_rowstride(), channels: pixels.get_n_channels(),
    source: [windowX, windowY, viewX, viewY] };
};
const selector = '".d-title .i-loader.spin"';
async function measure(legacy) {
  const hint = await evaluate(`(() => {
    let icon = document.querySelector(${selector});
    const legacyColor = Boolean(window.spinnerProbeColor);
    if (${legacy}) {
      // Reconstruct exactly the previous icon node; the unchanged mask and
      // generic stepped-rotation CSS still belong to the shared stylesheet.
      const copy = document.createElement('i');
      copy.className = icon.getAttribute('class').replace(' ws-loader', '');
      copy.setAttribute('aria-hidden', 'true');
      icon.replaceWith(copy);
      icon = copy;
    }
    const rect = icon.getBoundingClientRect(), style = getComputedStyle(icon);
    // Keep the actual header and geometry, but exclude adjacent text antialiasing
    // from the pixel region used to detect paint coming from the icon.
    if (!legacyColor) {
      window.spinnerProbeColor = style.color;
      icon.parentElement.style.setProperty("color", "transparent", "important");
    }
    icon.style.color = window.spinnerProbeColor;
    return { tag: icon.localName, animation: style.animationName, willChange: style.willChange,
      masked: style.webkitMaskImage !== 'none', size: [icon.clientWidth, icon.clientHeight],
      x: Math.floor(rect.x + rect.width / 2) - 10, y: Math.floor(rect.y + rect.height / 2) - 10 };
  })()`);
  // Let the first-view pane, fonts and other pending paint settle before sampling the arc.
  await wait(850);
  const frames = [], styles = [];
  for (let time = 0; time < 2400; time += 200) {
    await evaluate(`(() => {
      const animation = document.querySelector(${selector}).getAnimations()[0];
      animation.pause(); animation.currentTime = ${time + 10};
      return true;
    })()`);
    await wait(55);
    styles.push(await evaluate(`(() => {
      const style = getComputedStyle(document.querySelector(${selector}));
      return [style.strokeDashoffset, style.transform].join(" ");
    })()`));
    frames.push(snapshot(hint));
  }
  await wait(55);
  const still = snapshot(hint);
  let outsideChanged = 0;
  const outsideCoordinates = [];
  for (let y = 0; y < 20; y++) for (let x = 0; x < 20; x++) {
    if (x >= 4 && x <= 16 && y >= 4 && y <= 16) continue;
    const at = y * frames[0].row + x * frames[0].channels;
    if (frames.some(frame => [0, 1, 2].some(channel => frame.bytes[at + channel] !== frames[0].bytes[at + channel]))) {
      outsideChanged++;
      outsideCoordinates.push([x, y]);
    }
  }
  const hashes = frames.map(frame => GLib.compute_checksum_for_data(GLib.ChecksumType.SHA256, frame.bytes));
  return { ...hint, outsideChanged, frames: hashes, distinct: new Set(hashes).size, styleSteps: new Set(styles).size,
    outsideSample: outsideCoordinates.slice(0, 12), source: frames[0].source,
    colors: new Set(frames[0].bytes).size,
    stationary: GLib.compute_checksum_for_data(GLib.ChecksumType.SHA256, still.bytes) === hashes.at(-1) };
}
async function inspect() {
  let found = false;
  for (let attempt = 0; attempt < 160 && !found; attempt++) {
    found = await evaluate(`Boolean(document.querySelector(${selector}))`);
    if (!found) await wait(50);
  }
  if (!found) throw Error("The rendered worker's Working icon never became visible");
  const current = await measure(false), legacy = await measure(true);
  print(JSON.stringify({
    webkit: [WebKit2.get_major_version(), WebKit2.get_minor_version(), WebKit2.get_micro_version()].join("."),
    hardwarePolicy: view.get_settings().get_hardware_acceleration_policy(), current, legacy,
  }));
  if (current.tag !== "svg" || current.animation !== "ws-loader-turn" || current.willChange !== "auto"
      || current.masked || current.size.join(",") !== "12,12"
      || current.distinct < 9 || !current.stationary || current.outsideChanged !== 0
      || !legacy.masked || legacy.distinct < 9 || !legacy.stationary) {
    throw Error("The Working icon comparison did not meet its paint assertions");
  }
}
let failed = false, began = false;
view.connect("load-changed", (_web, event) => {
  if (event === WebKit2.LoadEvent.FINISHED && !began) {
    began = true;
    inspect().catch(error => { failed = true; logError(error); }).finally(() => Gtk.main_quit());
  }
});
view.load_uri(ARGV[0]);
Gtk.main();
window.destroy();
imports.system.exit(failed ? 1 : 0);
