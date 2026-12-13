# Third party

The app has no code dependencies. It bundles three fonts, all under the SIL Open Font License 1.1.
The licence texts sit next to the fonts in `Sources/Anathema/Resources/Fonts/` and are copied into the app.

| Font | Used for | Licence text |
|---|---|---|
| Pixelify Sans (400 and 600) | buttons, labels, titles, chips, the step list | `OFL-pixelify-sans.txt` |
| EB Garamond (variable, condensed to 80% at run time) | everything we say | `OFL-eb-garamond.txt` |
| Martian Mono (variable) | logs and paths | `OFL-martian-mono.txt` |

The fonts came from `anathema-web/public/fonts` as woff2 and were converted to TTF with fontTools (no other change).
