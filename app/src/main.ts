// Entry point: fonts, Material 3 tokens, the Material web components, then the app.
import "@fontsource-variable/roboto-flex";
import "material-symbols/outlined.css";
import "./theme/tokens.css";
import "@material/web/all.js";
import { applyTheme } from "./theme/theme";
import "./app-shell";

// A sensible theme before settings load (they may change the seed and mode).
applyTheme("#E8590C", "system");
