import "./styles/tokens.css";
import "./styles/app.css";
import { mount } from "svelte";
import App from "./App.svelte";
import { installNativeShellGuards } from "./lib/native";

installNativeShellGuards();

const target = document.getElementById("app");
if (!target) {
  throw new Error("Missing #app mount container");
}

mount(App, { target });
