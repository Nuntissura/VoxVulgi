// The migration-only process must not evaluate React, App or preference consumers.
const migration = (window as unknown as { __VOXVULGI_UI_PREFERENCES_MIGRATION__?: { nonce: string; origin: string } }).__VOXVULGI_UI_PREFERENCES_MIGRATION__;
if (migration) {
  void import("./lib/uiPreferenceMigration").then(({ runUiPreferenceMigration }) => runUiPreferenceMigration(migration));
} else {
  void Promise.all([import("react"), import("react-dom/client"), import("./DesktopBootstrap")]).then(([{ default: React }, { default: ReactDOM }, { default: DesktopBootstrap }]) => {
    ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(React.createElement(React.StrictMode, null, React.createElement(DesktopBootstrap)));
  });
}
