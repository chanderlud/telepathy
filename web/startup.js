// flutter_rust_bridge gives its channels the same names in every tab, and a tab that
// received another's messages would use their pointers in its own memory. Rust opens the
// channels again under the names they already have.
const tabSuffix = `_${crypto.randomUUID()}`;
window.BroadcastChannel = class extends BroadcastChannel {
    constructor(name) {
        super(name.startsWith('__frb_') && !name.endsWith(tabSuffix) ? name + tabSuffix : name);
    }
};

window.addEventListener('flutter-first-frame', () => {
    const loader = document.getElementById('telepathy-loader');
    loader.classList.add('is-hidden');
    loader.addEventListener('transitionend', () => loader.remove(), {once: true});
}, {once: true});

window.initializeTelepathyWasm = async () => {
    const url = new URL('pkg/telepathy_core.js', document.baseURI);
    const response = await fetch(url).catch(() => null);
    if (!response?.ok) throw new Error(`Failed to load ${url}`);
    // Every worker loads the script again from the address it had here. Each sound starts
    // two workers, and would wait for the server twice if that were the server's address.
    const script = document.createElement('script');
    script.src = URL.createObjectURL(await response.blob());
    await new Promise((resolve, reject) => {
        script.onload = resolve;
        script.onerror = () => reject(new Error(`Failed to run ${url}`));
        document.head.append(script);
    });

    // wasm-pack's no-modules output declares a global binding that the bridge
    // expects to find as a property on window.
    window.wasm_bindgen = wasm_bindgen;
    await wasm_bindgen({
        module_or_path: new URL('pkg/telepathy_core_bg.wasm', document.baseURI),
    });
};

// Flutter substitutes a quoted version or null; since 3.50 it also appends a
// deprecation comment, so read only the leading quoted value.
const workerVersion =
    document.currentScript.dataset.workerVersion.match(/^\s*"([^"]*)"/)?.[1] ?? null;
const controller = navigator.serviceWorker?.controller;
const bootstrapUrl = new URL('flutter_bootstrap.js', document.baseURI);
// An older Flutter worker may serve its cached bootstrap on the first reload.
if (workerVersion && controller &&
    new URL(controller.scriptURL).searchParams.get('v') !== workerVersion) {
    bootstrapUrl.searchParams.set('v', workerVersion);
}
const bootstrap = document.createElement('script');
bootstrap.src = bootstrapUrl;
document.head.append(bootstrap);
