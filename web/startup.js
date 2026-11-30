window.addEventListener('flutter-first-frame', () => {
    const loader = document.getElementById('telepathy-loader');
    loader.classList.add('is-hidden');
    loader.addEventListener('transitionend', () => loader.remove(), {once: true});
}, {once: true});

window.initializeTelepathyWasm = async () => {
    const script = document.createElement('script');
    script.src = new URL('pkg/telepathy_core.js', document.baseURI);
    await new Promise((resolve, reject) => {
        script.onload = resolve;
        script.onerror = () => reject(new Error(`Failed to load ${script.src}`));
        document.head.append(script);
    });

    // wasm-pack's no-modules output declares a global binding that the bridge
    // expects to find as a property on window.
    window.wasm_bindgen = wasm_bindgen;
    await wasm_bindgen({
        module_or_path: new URL('pkg/telepathy_core_bg.wasm', document.baseURI),
    });
};
