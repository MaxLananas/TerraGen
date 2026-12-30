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

## 6. Tuiles : formule exacte et téléchargement réel

Les deux moitiés du projet BlueMap concordent (code officiel lu dans le
dépôt `BlueMap-Minecraft/BlueMap`) :

- **Écriture** (plugin Java — `FileMapStorage`, `FileGridStorage.getItemPath`) :
  hires sous `tiles/0/` en `.prbm`, lowres sous `tiles/<lod>/` en `.png`.
  Le chemin encode les coordonnées de tuile chiffre par chiffre : la chaîne
  `"x" + tx + "z" + tz` est découpée après chaque chiffre, chaque fragment
  devient un dossier, le dernier est le nom du fichier.
- **Lecture** (webapp JS — `Map.loadMapArea`, `TileLoader`, `LowresTileLoader`,
  `Utils.pathFromCoords`) : lowres `tx = floor(x / (500 × 5^(lod−1)))` ;
  hires `tx = floor((x − translate.x) / tileSize.x)` avec les valeurs du
  `settings.json` servi (`tileSize [32,32]`, `translate [2,2]`).

**Vérifié par téléchargement réel** (job `mode=bluemap` de `build.yml`, sur
runners GitHub Actions — l'environnement de développement ne joint pas le
serveur et son fetch web rejette les binaires ; les journaux du job ne sont
pas lisibles depuis le sandbox, le script écrit donc tout dans
`docs/bluemap-refs/MANIFEST.txt`) :

- **Lowres lod1** : toutes les tuiles sondées répondent HTTP 200 (grilles
  3×3 complètes aux 4 sites). PNG dans `docs/bluemap-refs/`
  (`*-lowres.png`, `*-lowres3x3.png`).
- **Hires** : à l'unité 512 blocs, tout répond HTTP 204 vide — Montmartre
  compris. À l'unité **32 blocs** (le `tileSize [32,32]` du settings est en
  blocs dans la génération déployée du serveur), les `.prbm` existent
  partout (144/144 par mosaïque). Décodés par `tools/bluemap_refs.py`
  (parseur PRWM fidèle à `PRBMLoader.js`, format vérifié sur fichiers réels)
  et rendus en `docs/bluemap-refs/*-hires.png` (mosaïques ~384×384 blocs
  autour des points de la section 3). Mes premiers essais devinaient
  `x5028/z-10272` sans découpage par chiffres : doublement faux.

Limite du rendu hires maison : il colore les faces supérieures par
l'attribut `color` du PRBM, sans appliquer `ao`/`sunlight`/`blocklight`
(le viewer les applique dans son shader) — couleurs légèrement plus
claires/plates qu'à l'écran. Le rendu du serveur est aussi partiel : hors
zones construites/rendues, le fond lowres est une couleur unie (cyan,
magenta ou noir selon la passe) et le terrain généré nu est vert olive
uniforme.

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

## 10. Observations sur les tuiles réelles (téléchargées le 30/12/2026)

Rendus dans `docs/bluemap-refs/` (lowres 3×3 = 1500×1500 blocs ; hires =
mosaïques ~384×384 autour des points de la section 3). Voir la limite de
rendu en section 6 (hires sans éclairage du viewer).

**Serpent d'océan, Saint-Brevin** (`serpent-lowres3x3.png`, `serpent-hires.png`) :

- Plage de sable sec très large (15 à 30 blocs), plate, rendue quasi blanc
  cassé dans le modèle du serveur.
- Liseré de rivage sombre et continu (brun foncé, 1 à 3 blocs) entre le
  sable sec et l'eau : la ligne de sable mouillé.
- Le Serpent repose sur le sable plat au pied de la dune, côté eau peu
  profonde ; son squelette clair se distingue dans l'eau.
- Derrière la plage : dune végétalisée, puis le tissu pavillonnaire de
  Saint-Brevin.

**Pont du Gard, rive du Gardon** (`pont-du-gard-lowres3x3.png`, `pont-du-gard-hires.png`) :

- Grande nappe de sable sec clair sur la rive sud, entre la berge
  végétalisée et l'eau : le modèle exact d'un banc de rivière tel que le
  rework TerraGen le détecte sur la photo (clair, chaud, pente douce,
  bordé de végétation).
- Eau turquoise peu profonde au contact du banc, bleu soutenu au centre du
  chenal.
- Le pont traverse la rivière en diagonale ; la garrigue borde le sable à
  quelques blocs de la berge, sans transition herbeuse large.

**Pointe de Goury / Casquets** (`phare-de-goury-lowres3x3.png`, `phare-de-goury-hires.png`) :

- La zone de Goury elle-même est très peu construite sur le serveur :
  terrain généré nu (vert uniforme) et village sommaire — le phare
  n'apparaît pas en détail dans les tuiles récupérées. Les textures
  « rocher et sable » espérées à Goury ne sont donc pas observables
  directement dans ce rendu.
- Au large au nord-ouest, l'archipel des Casquets est rendu : rochers
  déchiquetés clairs (blanc cassé dans le rendu hires sans éclairage ;
  ocre dans le lowres ombré) sur mer bleu marine. C'est la référence de
  roche côtière réellement présente sur le serveur.
- Mer profonde bleu marine uniforme autour de la Hague ; côte en vert
  olive (terrain généré nu).

**Montmartre (témoin)** (`montmartre-temoin-lowres3x3.png`, `montmartre-temoin-hires.png`) :

- Tissu urbain complet et continu aux deux niveaux : toits en vert-gris
  moyen uniforme, rues blanc cassé, contours de parcelles. Confirme que
  le rendu est complet sur les secteurs construits — les 204 à 512 blocs
  et les zones vides à Goury sont des faits du serveur, pas des erreurs
  de formule.

**Enseignements pour le style plage TerraGen** (à valider par captures du
générateur avant tout durcissement) :

- Le sable sec *choisi par les builders BTE* est plus clair (quasi blanc
  cassé) que la moyenne du sable photographique ; le dégradé
  caractéristique est sable sec clair → liseré mouillé sombre et fin → eau.
- Le banc du Gardon valide le modèle du rework : nappe claire en berge
  végétalisée, eau peu profonde au contact.
- Ces observations portent sur le *rendu* du serveur (couleur moyenne des
  blocs ; hires sans l'éclairage du viewer) : elles orientent les teintes,
  elles ne remplacent pas la validation visuelle de nos propres rendus.
