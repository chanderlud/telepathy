{{flutter_js}}
{{flutter_build_config}}
// Without this, Flutter downloads fonts for emoji and many scripts from Google.
// fetch_fallback_fonts.sh puts them beside the app.
_flutter.loader.load({
  config: { fontFallbackBaseUrl: 'fallback_fonts/' },
  serviceWorkerSettings: { serviceWorkerVersion: {{flutter_service_worker_version}} },
});
