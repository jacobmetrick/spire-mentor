import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "../theme.css";
import "./pathing.css";
import PathingPage from "./PathingPage";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <PathingPage />
  </StrictMode>,
);
