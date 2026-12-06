import React from "react";
import ReactDOM from "react-dom/client";
import { bootstrapHttpRpcFromOrigin } from "./ipc/client";
import V2RootErrorBoundary from "./v2/components/V2RootErrorBoundary";
import V2App from "./v2/V2App";
import "./v2/v2.css";
import "./theme/tokens.css";

const root = document.getElementById("root");
const params =
  typeof window !== "undefined" ? new URLSearchParams(window.location.search) : null;
const envVersion = import.meta.env.VITE_UI_VERSION;
const useV1 =
  params?.get("v2") !== "1" && (params?.get("v1") === "1" || envVersion === "v1");

const LazyV1App = React.lazy(() => import("./App"));

function mountApp(): void {
  if (root === null) return;
  ReactDOM.createRoot(root).render(
    <React.StrictMode>
      <V2RootErrorBoundary>
        {useV1 ? (
          <React.Suspense fallback={null}>
            <LazyV1App />
          </React.Suspense>
        ) : (
          <V2App />
        )}
      </V2RootErrorBoundary>
    </React.StrictMode>,
  );
}

// Kick off `/rpc-config.json` discovery in parallel (awaited lazily by `invoke()`),
// so React mounts and paints immediately without network stall.
void bootstrapHttpRpcFromOrigin();
mountApp();
