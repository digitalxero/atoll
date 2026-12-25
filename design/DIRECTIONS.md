# Atoll design study

**Selected direction — [Reef](./BRAND.md).** The website, admin console and identity use Reef. The original exploration follows for reference.

Four ways to express a ring of writable peers, each with a different first task for the operator. The cluster, the orders and the rules stay the same when changing designs. All figures and actions belong to a local simulation.

## Lagoon

Sea floor `#052F36`, current `#066B61`, shallows `#86F5D5`, foam `#EFF8F6`, salt `#FFFFFF`. Use DM Sans with compact spacing at display sizes. A continuous coastline broken into three islands forms the mark.

Left-align the message over open ocean. Let a real-looking reef hold three selectable peers. In the console, the map gets the center of the page and opening a peer reveals what it can hold.

```
site                               console
[Atoll    platform      console]    [rail | cluster         add peer]
[One database.   o~~~~~~o    ]    [     |   o-------o             ]
[Many shores.      ~~o~      ]    [     |      o           stats  ]
[explore      trace a write  ]    [     | traffic        activity ]
```

## Signal

Midnight `#060919`, panel `#10162C`, voltage `#476AFF`, ice `#70E5FF`, flash `#FFAC6A`, text `#F3F6FF`. Space Grotesk for headings and controls. IBM Plex Mono for actual samples, readings and identifiers. The mark is a loop of short strokes with changing phase.

Make the first interaction a write. A luminous field of moving points carries the event to a client. Use horizontal navigation in the console so a high-frequency chart and event feed have a full time axis.

```
site                                console
[atoll          clients   console]  [atoll  cluster  nav     command]
[     Every write goes live.     ]  [rate   readers    latency   lag]
[    (( event orbit ))           ]  [------- traffic ------| feed  ]
[   send write    received       ]  [       peer table     |       ]
```

## Reef

Pulp `#FFFAE9`, sunshine `#FFDF69`, ink `#31213F`, guava `#FA6849`, lilac `#C9B7FF`, palm `#ACE3BE`. Use Bricolage Grotesque with emphatic weight changes. The soft mark has three round lobes around a small triangular lagoon.

Friendly islands and a short, left-aligned story lead to the question of where a row belongs. In the console, look up a customer first and let each location answer in plain English. Keep the interaction as direct as reading a postcard.

```
site                                console
[atoll       guide        try it]   [atoll       workspace      nav]
[  illustrated    A home for    ]   [Where is [customer] ?   check ]
[  archipelago    every row.    ]   [Oregon   Frankfurt    Tokyo   ]
[                 test a rule   ]   [orders                 activity]
```

## Meridian

Porcelain `#F5F5F3`, carbon `#212124`, red lacquer `#A21E38`, lead `#67676E`, stone `#DEE0DE`, white `#FFFFFF`. Newsreader for titles and the logotype. DM Sans for the working interface. Three sharply cut sections form one open architectural ring.

Align a large editorial title with a sculptural model of placement boundaries. Give the console a master-detail structure so an operator sees the rule, its effect on the table and the next action in one view.

```
site                               console
[Atoll       index      console]   [Atoll  estate     audit     tools]
[The geography   /porcelain\   ]   [nav | residency     | inspector  ]
[of data.        \  ring   /   ]   [    | rules x peers | row impact ]
[read principle   fig controls ]   [    | change log    | edit rule  ]
```

## Review before implementation

A generic global map could sell a CDN, a glowing ring could sell a network and an island photo could sell travel. Each needs a database action. The lagoon places a write at a named peer, Signal follows a commit to a subscriber, Reef answers a customer placement question, and Meridian explains which copies and reads a rule removes. The console layouts follow these actions. A universal card dashboard with four skins would obscure that choice.

Keep 300,000 writes per second a design target. Do not imply measured throughput, production compatibility, compliance or a running cloud deployment. A denied location must hide matching rows from the simulated client even if the user switches designs. Administrative policy inspection is separate from the client view.
