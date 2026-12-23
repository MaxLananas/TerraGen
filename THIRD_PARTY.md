# Third-party code and data

## Terra++

The projection in `src/projection.rs` and the table `assets/conformal.gz` are ported from
[Terra++](https://github.com/BuildTheEarth/terraplusplus), under this license:

```
MIT License

Copyright (c) 2020 BuildTheEarth.net

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## MC Exporter

`crates/mc-exporter` is a copy of [MC Exporter](https://github.com/SkyNigh1/mc-exporter), MIT, see its `LICENSE`.

## Data downloaded while the application runs

None of it is shipped with TerraGen. If you publish what you generate, credit the sources:

- **IGN** (LiDAR HD, BD TOPO, aerial photos, CoSIA) and **DGFiP** (cadastre): Licence Ouverte / Etalab 2.0
- **OpenStreetMap**: © OpenStreetMap contributors, ODbL
- **Panoramax**: street photos, Licence Ouverte 2.0 or CC BY-SA 4.0 depending on the contributor
- **Ville de Paris** (street plan): open data, ODbL

Minecraft textures and models are read from your own copy of the game, or downloaded from Mojang's servers.
TerraGen is not affiliated with Mojang, Microsoft or BuildTheEarth.
