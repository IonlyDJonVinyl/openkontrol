/// <reference types="vite/client" />
import "@fontsource-variable/inter";
import "@fontsource-variable/jetbrains-mono";
import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./index.css";

if ("__TAURI_IPC__" in window) {
  // WebView navigation and image dragging have no role in the desktop UI.
  document.addEventListener("dragstart", (event) => {
    if (event.target instanceof HTMLImageElement) event.preventDefault();
  });
  for (const type of ["dragover", "drop"] as const) {
    document.addEventListener(type, (event) => {
      const types = event.dataTransfer?.types ?? [];
      if (types.includes("Files") || types.includes("text/uri-list")) event.preventDefault();
    });
  }
  if (import.meta.env.PROD) {
    document.addEventListener("contextmenu", (event) => event.preventDefault());
    document.addEventListener("keydown", (event) => {
      const key = event.key.toLowerCase();
      const command = event.ctrlKey || event.metaKey;
      if (key === "f12" || key === "f5"
        || (command && event.shiftKey && ["i", "j", "c"].includes(key))
        || (command && ["o", "r", "s"].includes(key))
        || (event.altKey && ["arrowleft", "arrowright"].includes(key))) event.preventDefault();
    });
  }
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
