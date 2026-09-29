import { useHarness } from "../store";

// Transient status toast. Visibility is driven entirely by `state.toast`,
// which the store clears on a timer.
export function Toast() {
  const { state } = useHarness();
  if (!state.toast) return null;
  return (
    <div
      className={`toast${state.toast.error ? " error" : ""}`}
      id="toast"
      role="status"
    >
      {state.toast.message}
    </div>
  );
}
