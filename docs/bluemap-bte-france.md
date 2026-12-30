# Carte BTE France (BlueMap) — analyse

Ce document consigne ce qui a été **vérifié** sur la carte web de BTE France
(`map.btefrance.fr`), comment ses coordonnées se lisent, et où se trouvent les
lieux de référence utilisés pour le style des plages dans TerraGen.

Sources : le `settings.json` réel du serveur, les liens fournis par
l'utilisateur, la documentation officielle du projet BlueMap, le dépôt
`BTE-France/TerraPlusMinus`, et le portage Python de `src/projection.rs`
corrigé et recoupé ce jour (voir « Validation croisée »). Ce qui n'a pas pu
être vérifié est dit comme tel, en section 6.

## 1. Comment lire une URL BlueMap

Le viewer BlueMap encode la caméra dans le fragment de l'URL :

```
#<map-id>:<x>:<y>:<z>:<distance>:<pitch>:<yaw>:<…>:<perspective|flat>
```

- `x`, `z` : coordonnées **blocs** du monde Minecraft dans la projection BTE
  (les mêmes que celles que calcule `src/projection.rs` — voir section 3).
- `y` : altitude de la caméra.
- `distance` : distance caméra → point visé. Petite = on regarde le point
  désigné ; très grande = l'ancre est le point *caméra*, pas le sujet.
- `perspective` / `flat` : mode de vue.

Conversion blocs ↔ lon/lat : `projection::to_geo` / `projection::from_geo`
dans TerraGen. La projection est la Dymaxion conforme de BTE, validée contre
Terra++ 2.2.1 sur 3 000 points (écart < 1e-3 bloc, `tests/projection.rs`).

## 2. Décodage des liens de référence

| Lien | Ancre (x:y:z, distance) | Inverse lon/lat | Lecture |
|---|---|---|---|
| Serpent d'océan | `2454074:2:-4996597`, dist. 88 | (−2.17082, 47.26777) | Saint-Brevin-les-Pins, face à la plage : distance courte, l'ancre est le point visé. Cohérent. |
| Pont du Gard | `2790216:0:-4422437`, dist. 194667 | (4.12611, 43.59013) | Distance énorme : l'ancre est la **caméra**, très éloignée. Cet inverse n'est **pas** le monument. |

Le monument du Pont du Gard, converti depuis son lon/lat approché
(4.535, 43.9475), tombe en blocs BTE **(2835378, −4450810)** — c'est ce point
qu'il faut viser pour l'observer, pas l'ancre du lien partagé.

## 3. Coordonnées BTE des lieux de référence

Calculées avec la projection TerraGen (même code que les tests, recoupé
section 4). Ancres prêtes à ouvrir dans un navigateur réel (WebGL requis) :

| Lieu | lon/lat d'entrée | Blocs BTE (x, z) | Ancre à ouvrir |
|---|---|---|---|
| Serpent d'océan (Saint-Brevin) | −2.2067, 47.2825 (approché) | ≈ (2452056, −4999231) | `2454074:2:-4996597:88` (lien d'origine, point visé) |
| Pont du Gard | 4.535, 43.9475 (approché) | (2835378, −4450810) | `#btefrance:2835378:60:-4450810:600:0.25:0:0:0:perspective` |
| Phare de Goury (pointe du Cotentin) | −1.9544, 49.7208 | (2573687, −5259407) | `#btefrance:2573687:40:-5259407:300:0.25:0:0:0:perspective` |
| Île Aucard, Tours (contrôle captures) | 0.69, 47.4006 | (2671557, −4931416) | `#btefrance:2671557:40:-4931416:1200:0.25:0:0:0:perspective` |

Notes honnêtes : les entrées lon/lat « approchées » (Saint-Brevin, Pont du
Gard) sont des positions de commune/monument arrondies, pas des relevés au
mètre — les blocs calculés sont donc le centre approximatif du lieu, à
quelques centaines de mètres près. L'ancre du lien Serpent, elle, est le
point visé exact de la capture partagée par l'utilisateur.

## 4. Validation croisée

- **Montmartre** (lon/lat de référence du projet, 2.3418, 48.8846) converti :
  (2852058, −5053081). Le `startPos` du serveur (point de vue par défaut de
  la carte) est (2852010, −5052977) : écart ≈ 115 blocs sur une échelle de
  7 318 262 — le point de départ du viewer est donc bien dans le secteur de
  Montmartre, ce qui recoupe la projection à la précision d'un point de vue
  libre, pas d'un monument.
- Le portage Python de `projection.rs` (utilisé pour ces décodages) avait un
  bug de remplissage du champ conforme (`range(N-v)` au lieu de
  `range(N-v+1)`) qui faisait diverger le Pont du Gard ; corrigé, les trois
  conversions directes et les deux inverses ci-dessus sont cohérents avec
  les lieux réels, et Montmartre recoupe le serveur.

## 5. Configuration réelle du serveur (`settings.json`)

Récupéré sur `https://map.btefrance.fr/maps/btefrance/settings.json` :

```json
{"name":"BTE France","hires":{"tileSize":[32,32],"scale":[1,1],"translate":[2,2]},
"lowres":{"tileSize":[500,500],"lodFactor":5,"lodCount":3},
"startPos":[2852010,-5052977],"skyColor":[0.49,0.67,1,1],"voidColor":[0,0,0,1],
"ambientLight":0.1,"skyLight":1.0,"perspectiveView":true,"flatView":true,"freeFlightView":true}
```

Lecture :

- `hires.tileSize [32,32]` : tuiles haute résolution de 32×32 chunks
  (512×512 blocs), échelle 1:1, décalage `translate [2,2]`.
- `lowres` : tuiles basse résolution de 500×500, 3 niveaux de détail
  (facteur 5 entre niveaux) — c'est ce fond qui s'affiche quand on zoome loin.
- `startPos` : point de vue d'ouverture (secteur Montmartre, cf. section 4).
- Vues perspective, plate et vol libre toutes actives.

## 6. Tuiles : formule exacte (code officiel) et URLs des lieux de référence

Les deux moitiés du projet BlueMap concordent, lues dans le code source
officiel (dépôt `BlueMap-Minecraft/BlueMap`, cloné et lu pour cette analyse) :

- **Écriture** (plugin Java — `FileMapStorage`, `FileGridStorage.getItemPath`) :
  hires sous `tiles/0/` en `.prbm` (suffixe `.gz` si compression activée),
  lowres sous `tiles/<lod>/` en `.png`. Le chemin encode les coordonnées de
  tuile chiffre par chiffre : la chaîne `"x" + tx + "z" + tz` est découpée
  après chaque chiffre, chaque fragment devient un dossier, le dernier est le
  nom du fichier. Ex. tuile (5026, −10273) → `x5/0/2/6/z-1/0/2/7/3.prbm`.
- **Lecture** (webapp JS — `Map.loadMapArea`, `TileLoader`, `LowresTileLoader`,
  `Utils.pathFromCoords`/`splitNumberToPath`, même découpage par chiffres) :
  - hires : `tx = floor((x − translate.x) / tileSize.x)`. Le `settings.json`
    du serveur donne `tileSize [32,32]` : c'est le format historique BlueMap,
    en **chunks** — 32 chunks = 512 blocs par tuile, avec `translate [2,2]`
    lui aussi issu du settings. (La branche de développement actuelle du
    webapp est en migration de format sur ce point ; pour le couple
    plugin/webapp déployé sur ce serveur, dont le settings est en chunks,
    l'unité des tuiles sur disque est 512 blocs — seule lecture cohérente avec
    une carte fonctionnelle.)
  - lowres : `tx = floor(x / (500 × 5^(lod−1)))`, lod 1 à 3 — 500 blocs/tuile
    en lod1, ×5 par niveau.

URLs calculées pour les lieux de référence (tuile contenant le point ;
préfixe commun `https://map.btefrance.fr/maps/btefrance`) :

| Lieu | Hires (`.prbm`, à rendre via le viewer) | Lowres lod1 (`.png`, ouvrable comme image) |
|---|---|---|
| Serpent d'océan | `tiles/0/x4/7/9/3/z-9/7/5/9.prbm` | `tiles/1/x4/9/0/8/z-9/9/9/4.png` |
| Pont du Gard | `tiles/0/x5/5/3/7/z-8/6/9/3.prbm` | `tiles/1/x5/6/7/0/z-8/9/0/2.png` |
| Phare de Goury | `tiles/0/x5/0/2/6/z-1/0/2/7/3.prbm` | `tiles/1/x5/1/4/7/z-1/0/5/1/9.png` |

Lod2/lod3 par la même formule (ex. Goury : `tiles/2/x1/0/2/9/z-2/1/0/4.png`,
`tiles/3/x2/0/5/z-4/2/1.png`). Mes premiers essais devinaient
`tiles/1/x1116/z-1769.png` et `tiles/0/x5028/z-10272.prbm` : ni le découpage
par chiffres ni les coordonnées de tuile n'étaient bons — d'où les 500.

**Récupération depuis cet environnement : limite démontrée, pas devinée.**
Le sandbox ne joint pas le serveur en direct (réseau limité à
GitHub/PyPI/npm ; curl vers `map.btefrance.fr` = échec SSL, y compris sur le
`settings.json` pourtant fetchable). Tout passe donc par l'outil de fetch
web, dont le comportement a été calibré par contrôles :

- fichier texte existant (`settings.json`) → contenu rendu ;
- fichier texte inexistant (contrôle inventé) → erreur générique ;
- **tout contenu binaire → HTTP 500**, qu'il existe (icône POI
  `assets/icons/yellow.png`, certaine) ou non (icône inventée), y compris les
  tuiles aux URLs ci-dessus, testées une à une.

Le fetch rejette donc les binaires sans distinguer existence et absence : il
ne peut ni confirmer ni montrer une tuile. Les URLs ci-dessus sont calculées
depuis le code officiel et les settings réels du serveur — formule certaine,
contenu non observé ici. Les PNG lowres s'ouvrent directement comme images
dans un navigateur ; pour les `.prbm`, passer par les ancres du viewer
(section 3). L'observation directe des tuiles exige un navigateur réel
(WebGL) ou un accès réseau direct au serveur.

## 7. Points d'intérêt observés

La liste POI publique de la carte (lue via le viewer) contient entre autres :
« Phare du plateau du Four », « Phare de Ouistreham », « Phare Saint-Louis »,
« Pont de Normandie », « Moulin à vent du Cotentin », « Saint-Malo »…
Icônes colorées par catégorie (jaune, vert, orange, bleu).

« Phare de Goury » n'apparaît pas dans le premier tronçon lu de la liste
(7 tronçons au total, liste complète de la France — non parcourue en entier,
trop coûteuse sans filtrage). Je ne conclus donc pas à son absence : ses
coordonnées BTE sont calculées et recoupées (sections 3–4), et l'ancre de la
section 3 mène directement au bon endroit sur la carte.

## 8. TerraPlusMinus : le générateur du serveur

Le monde rendu par la carte est généré par **TerraPlusMinus**, fork
`BTE-France/TerraPlusMinus` (org BTE France) du projet
`BTE-Germany/TerraPlusMinus` : plugin Paper 1.20.6–1.21 qui génère le terrain
en projection de BuildTheEarth, avec lidar supporté comme dans Terra++.

- `/tpll <lat> <lon> [hauteur]` : téléporte aux coordonnées réelles —
  c'est l'équivalent serveur de nos conversions lon/lat ↔ blocs.
- `/where`, `/offset` : localisation et décalage du monde.

C'est la même famille de projection que celle de TerraGen (`projection.rs`
est validée contre Terra++ 2.2.1, l'ancêtre de TerraMinus) : les coordonnées
de la section 3 sont donc directement valables en jeu sur le serveur BTE
France comme dans nos `.schem`.

## 9. Références plage BTE et adoption dans TerraGen

Règle BTE à appliquer partout : les blocs sont choisis **par texture et par
couleur**, jamais par leur fonction. Un bloc « inhabituel » dans un build BTE
est normal, c'est le geste de texturing.

Références fournies par l'utilisateur :

- **Serpent d'océan** (Saint-Brevin) : le texturing de plage y utilise
  `stripped_jungle_wood`, `jungle_planks`, `stripped_birch_log`,
  `suspicious_sand` (états `dusted`), `sand`, `fletching_table`,
  `chiseled_bookshelf`, `oak_planks`, `stripped_oak_wood`, `granite`,
  `brown_mushroom_block`.
- **Pont du Gard** et **Phare de Goury** (rocher + sable du Cotentin) :
  références de côte rocheuse et de plage.
- Deux images jointes analysées précédemment (terrasses de sables clairs
  mouchetés, dégradés sable sec → humide → eau).

État dans TerraGen aujourd'hui :

- **Déjà aligné** : `palette.rs` choisit les blocs par couleur OKLab
  mesurée sur la texture, jamais par nom — c'est la règle BTE.
- **Rework plages/bancs committé** (détection photo des bancs de rivière,
  dégradés sable sec/mouillé) : attend sa preuve visuelle par superposition
  satellite (`TERRAGEN_PLAGES`, dump `plages.png`).
- **Pas encore adoptés** : `suspicious_sand` (états `dusted` 0–3),
  `fletching_table`, `chiseled_bookshelf` sont exclus du catalogue (liste
  `EXCLUDED` + variantes simples seulement dans `catalog()`). Les admettre
  comme candidats « sable moucheté » est le prochain pas — mais seulement
  après validation visuelle sur captures, pas à l'aveugle : un bloc à face
  supérieure très marquée peut aussi salir une plage au lieu de la texter.
