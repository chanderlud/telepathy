// flutter_rust_bridge gives its channels the same names in every tab, and a tab that
// received another's messages would use their pointers in its own memory. Rust opens the
// channels again under the names they already have.
const tabSuffix = `_${crypto.randomUUID()}`;
window.BroadcastChannel = class extends BroadcastChannel {
    constructor(name) {
        super(name.startsWith('__frb_') && !name.endsWith(tabSuffix) ? name + tabSuffix : name);
    }
};

// Rust's tasks wait for each other with Atomics.waitAsync, and the browser wakes them in a
// later turn of its event loop. A page that closes gets no such turn, so a hang-up would
// never be sent. This keeps the waits, so that runWokenTasks can wake the tasks itself.
const waits = new Set();
const waitAsync = Atomics.waitAsync;
if (waitAsync) {
    Atomics.waitAsync = (cells, index, value) => {
        const result = waitAsync.call(Atomics, cells, index, value);
        if (!result.async) return result;
        const wait = {isOver: () => Atomics.load(cells, index) !== value};
        const over = new Promise(resolve => {
            wait.end = () => {
                waits.delete(wait);
                resolve('ok');
            };
        });
        waits.add(wait);
        result.value.then(wait.end);
        return {async: true, value: over};
    };
}

// Runs in microtasks, which the browser finishes before it goes on to close the page. A
// woken task can take a few of them to wake the next one.
function runWokenTasks() {
    const deadline = performance.now() + 100;
    let idleSteps = 0;
    const step = () => {
        const woken = [...waits].filter(wait => wait.isOver());
        woken.forEach(wait => wait.end());
        idleSteps = woken.length ? 0 : idleSteps + 1;
        if (idleSteps < 50 && performance.now() < deadline) queueMicrotask(step);
    };
    step();
}

window.onTelepathyPageExit = leave => window.addEventListener('pagehide', () => {
    leave();
    runWokenTasks();
});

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
