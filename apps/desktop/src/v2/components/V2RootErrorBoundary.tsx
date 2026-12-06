import React from "react";

interface V2RootErrorBoundaryState {
  readonly error: string | null;
}

export interface V2RootErrorBoundaryProps {
  readonly children: React.ReactNode;
}

/**
 * Root React ErrorBoundary wrapping the application mount in `main.tsx`.
 * Follows `V2ViewErrorBoundary`'s recovery pattern at the top level so an
 * uncaught render error presents a recovery screen instead of a blank window.
 */
export default class V2RootErrorBoundary extends React.Component<
  V2RootErrorBoundaryProps,
  V2RootErrorBoundaryState
> {
  state: V2RootErrorBoundaryState = { error: null };

  static getDerivedStateFromError(err: unknown): V2RootErrorBoundaryState {
    const message = err instanceof Error ? err.message : String(err);
    return { error: message || "Unexpected application error" };
  }

  render(): React.ReactNode {
    if (this.state.error !== null) {
      return (
        <div
          role="alert"
          data-testid="v2/root-error-boundary"
          className="flex h-screen w-screen flex-col items-center justify-center gap-3 bg-[var(--v2-surface)] p-6 text-center text-[var(--v2-fg)]"
        >
          <p className="text-[14px] font-semibold text-[var(--v2-del-fg)]">
            Something went wrong
          </p>
          <p className="v2-mono max-w-lg break-words text-[12px] text-[var(--v2-fg-muted)]">
            {this.state.error}
          </p>
          <button
            type="button"
            onClick={() => window.location.reload()}
            className="v2-btn v2-btn-primary mt-1"
          >
            Reload
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}
