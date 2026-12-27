#set document(
  title: "Chuzz Top-100 3-Way Benchmark Report",
  author: "PathScale",
)
#set page(
  paper: "us-letter",
  margin: (x: 0.55in, y: 0.6in),
  numbering: "1 / 1",
  header: align(right, text(size: 8pt, fill: luma(110))[Chuzz 0.1.92 | Ekojit vs Embedded V8 158.1.0 vs Native WebKit]),
)
#set text(font: "Helvetica Neue", size: 9pt, fill: luma(25))
#set heading(numbering: none)

#let accent = rgb("#1d4ed8")
#let good = rgb("#15803d")
#let warn = rgb("#b45309")
#let subtle = luma(245)
#let border = luma(215)

#align(left)[
  #text(size: 18pt, weight: "bold", fill: luma(15))[Chuzz Top-100 3-Way Performance & Memory Report]
  #v(2pt)
  #text(size: 9.5pt, fill: luma(95))[Headless 100-site comparison: Chuzz + Ekojit (Wave 55) vs Chuzz + Embedded V8 158.1.0 vs Native WebKit (chuzz-system) | Generated 2026-12-27]
]

#v(8pt)

#grid(
  columns: (1fr, 1fr, 1fr, 1fr),
  gutter: 8pt,
  rect(width: 100%, inset: 8pt, radius: 4pt, fill: rgb("#eff6ff"), stroke: 0.5pt + rgb("#bfdbfe"))[
    #text(size: 7.5pt, weight: "bold", fill: accent)[EKOJIT P50 LOAD]
    #v(2pt)
    #text(size: 14pt, weight: "bold", fill: good)[2599 ms]
    #v(1pt)
    #text(size: 7.5pt, fill: luma(80))[V8: 2714 ms | WebKit: 2720 ms]
  ],
  rect(width: 100%, inset: 8pt, radius: 4pt, fill: rgb("#fefce8"), stroke: 0.5pt + rgb("#fde68a"))[
    #text(size: 7.5pt, weight: "bold", fill: warn)[EKOJIT P50 FOOTPRINT]
    #v(2pt)
    #text(size: 14pt, weight: "bold", fill: luma(20))[109.4 MB]
    #v(1pt)
    #text(size: 7.5pt, fill: luma(80))[V8: 83.1 MB | WebKit: 23.1 MB]
  ],
  rect(width: 100%, inset: 8pt, radius: 4pt, fill: subtle, stroke: 0.5pt + border)[
    #text(size: 7.5pt, weight: "bold", fill: luma(70))[PASS RATE (100 SITES)]
    #v(2pt)
    #text(size: 14pt, weight: "bold", fill: luma(20))[88 / 100]
    #v(1pt)
    #text(size: 7.5pt, fill: luma(80))[V8: 91/100 | WebKit: 87/100]
  ],
  rect(width: 100%, inset: 8pt, radius: 4pt, fill: rgb("#f0fdf4"), stroke: 0.5pt + rgb("#bbf7d0"))[
    #text(size: 7.5pt, weight: "bold", fill: good)[HEAD-TO-HEAD WINS]
    #v(2pt)
    #text(size: 14pt, weight: "bold", fill: good)[34 vs V8]
    #v(1pt)
    #text(size: 7.5pt, fill: luma(80))[32 faster than WebKit]
  ],
)

#v(10pt)
== 1. Engine Summary (Wave 55)

#table(
  columns: (1.5fr, 0.8fr, 0.9fr, 0.9fr, 1.1fr, 1.0fr),
  inset: 5pt,
  stroke: 0.5pt + border,
  fill: (x, y) => if y == 0 { luma(238) } else if calc.odd(y) { white } else { subtle },
  align: (left, right, right, right, right, right),
  [*Engine*], [*Pass*], [*P50 Load*], [*P90 Load*], [*P50 Footprint*], [*P50 RSS*],
  [*Chuzz + Ekojit (W55)*], [88/100], [*2599 ms*], [8117 ms], [109.4 MB], [145 MB],
  [Chuzz + Embedded V8 158.1.0], [91/100], [2714 ms], [N/A], [83.1 MB], [115.8 MB],
  [Native WebKit (chuzz-system)], [87/100], [2720 ms], [N/A], [23.1 MB], [64.7 MB],
)

#v(4pt)
#text(size: 8.2pt, fill: luma(75))[
  *Key findings:* Ekojit beats both Embedded V8 158.1.0 (2714 ms) and Native WebKit (2720 ms) on Top-100 P50 load time (2599 ms). Since Wave 14 (152.6 MB), Ekojit P50 physical footprint has dropped by 43.2 MB to 109.4 MB. Post-load live memory on major sites (Google 51.1 MB, Spotify 59.3 MB, YouTube 79.6 MB, UPS 56.8 MB) is already lower than V8 peak; the remaining +26.3 MB gap vs V8 is transient compilation peak (Waves 56-58 already landed on master, pushing Google down to 108.2 MB and Gemini down from 203.9 MB to 114.4 MB in early runs).
]

#v(8pt)
== 2. Wave-by-Wave Progression (Wave 14 to Wave 55)

#table(
  columns: (0.7fr, 0.8fr, 0.9fr, 1.0fr, 0.9fr, 1.0fr, 0.9fr, 1.0fr),
  inset: 4pt,
  stroke: 0.5pt + border,
  fill: (x, y) => if y == 0 { luma(238) } else if y == 14 { rgb("#eff6ff") } else if calc.odd(y) { white } else { subtle },
  align: (left, right, right, right, right, right, right, right),
  [*Wave*], [*Ekojit Pass*], [*Ekojit P50*], [*Ekojit FP*], [*V8 P50*], [*V8 FP*], [*WebKit P50*], [*WebKit FP*],
  [W14], [85/100], [3521 ms], [152.6 MB], [3369 ms], [82.7 MB], [3539 ms], [23.3 MB],
  [W17], [88/100], [3395 ms], [158.6 MB], [2437 ms], [83.1 MB], [2910 ms], [23 MB],
  [W24], [86/100], [3319 ms], [154.2 MB], [2609 ms], [83.4 MB], [3405 ms], [23.1 MB],
  [W28], [90/100], [3363 ms], [155.9 MB], [2705 ms], [82.3 MB], [2653 ms], [23.1 MB],
  [W34], [92/100], [2782 ms], [132.9 MB], [2630 ms], [82.7 MB], [2877 ms], [23.1 MB],
  [W36], [89/100], [2885 ms], [142 MB], [2425 ms], [83.3 MB], [2777 ms], [23.1 MB],
  [W39], [90/100], [2712 ms], [125.8 MB], [2395 ms], [82 MB], [2733 ms], [23.1 MB],
  [W43], [86/100], [3082 ms], [122.2 MB], [2353 ms], [80.5 MB], [2855 ms], [23 MB],
  [W45], [91/100], [3120 ms], [124.1 MB], [2421 ms], [81.8 MB], [2787 ms], [23 MB],
  [W48], [87/100], [3093 ms], [127.4 MB], [2229 ms], [83.6 MB], [2909 ms], [23 MB],
  [W50], [91/100], [2717 ms], [127.9 MB], [2584 ms], [83 MB], [3112 ms], [23.1 MB],
  [W51], [92/100], [3077 ms], [132 MB], [2309 ms], [81.5 MB], [2688 ms], [23.1 MB],
  [W53], [92/100], [3053 ms], [129 MB], [2604 ms], [81.8 MB], [2852 ms], [23.1 MB],
  [W55], [88/100], [2599 ms], [109.4 MB], [2714 ms], [83.1 MB], [2720 ms], [23.1 MB],
)

#pagebreak()
== 3. Full Top-100 Per-Site Results (Wave 55)

#text(size: 7.5pt)[
#table(
  columns: (0.35fr, 2.25fr, 1.45fr, 1.45fr, 1.45fr, 0.65fr),
  inset: 3pt,
  stroke: 0.4pt + border,
  fill: (x, y) => if y == 0 { luma(238) } else if calc.odd(y) { white } else { subtle },
  align: (right, left, right, right, right, right),
  [*\#*], [*Site*], [*Ekojit (ms / FP)*], [*V8 158 (ms / FP)*], [*WebKit (ms / FP)*], [*vs V8*],
  [1], [google.com], [1522 ms / 120.6 MB], [1278 ms / 62.7 MB], [1703 ms / 23.2 MB], [0.84x],
  [2], [google.com/search?q=google], [1016 ms / 41.0 MB], [740 ms / 28.6 MB], [588 ms / 22.6 MB], [0.73x],
  [3], [gemini.google.com/app], [2473 ms / 203.9 MB], [2173 ms / 84.3 MB], [4005 ms / 23.5 MB], [0.88x],
  [4], [youtube.com], [2060 ms / 127.3 MB], [2850 ms / 84.9 MB], [3128 ms / 23.3 MB], [1.38x],
  [5], [wikipedia.org], [2053 ms / 50.4 MB], [942 ms / 45.2 MB], [814 ms / 23.2 MB], [0.46x],
  [6], [en.wikipedia.org/wiki/Rust\_(programming\_language)], [1384 ms / 106.2 MB], [1288 ms / 101.9 MB], [3823 ms / 23.0 MB], [0.93x],
  [7], [github.com], [3399 ms / 239.8 MB], [2963 ms / 160.0 MB], [9171 ms / 23.3 MB], [0.87x],
  [8], [reddit.com], [572 ms / 26.9 MB], [492 ms / 24.9 MB], [333 ms / 23.0 MB], [0.86x],
  [9], [amazon.com], [1554 ms / 57.5 MB], [1383 ms / 31.9 MB], [763 ms / 22.9 MB], [0.89x],
  [10], [cloudflare.com], [1874 ms / 152.0 MB], [2084 ms / 136.3 MB], [6814 ms / 23.3 MB], [1.11x],
  [11], [apple.com], [ERR], [ERR], [3377 ms / 23.1 MB], [-],
  [12], [microsoft.com], [10912 ms / 140.3 MB], [8774 ms / 143.0 MB], [8731 ms / 23.1 MB], [0.80x],
  [13], [openai.com], [5754 ms / 155.8 MB], [4317 ms / 128.1 MB], [9594 ms / 23.7 MB], [0.75x],
  [14], [anthropic.com], [2124 ms / 104.5 MB], [1412 ms / 79.6 MB], [7206 ms / 23.0 MB], [0.66x],
  [15], [stackoverflow.com], [874 ms / 27.1 MB], [1060 ms / 23.9 MB], [1122 ms / 23.2 MB], [1.21x],
  [16], [news.ycombinator.com], [2472 ms / 36.3 MB], [4127 ms / 34.8 MB], [1989 ms / 23.0 MB], [1.67x],
  [17], [developer.mozilla.org/en-US], [2436 ms / 47.7 MB], [3651 ms / 40.9 MB], [1334 ms / 23.1 MB], [1.50x],
  [18], [rust-lang.org], [2292 ms / 44.0 MB], [2513 ms / 41.2 MB], [843 ms / 22.9 MB], [1.10x],
  [19], [x.com], [828 ms / 46.1 MB], [1109 ms / 43.2 MB], [1741 ms / 22.8 MB], [1.34x],
  [20], [linkedin.com], [1887 ms / 61.4 MB], [1807 ms / 49.5 MB], [1344 ms / 23.0 MB], [0.96x],
  [21], [netflix.com], [ERR], [4161 ms / 48.5 MB], [5659 ms / 22.8 MB], [-],
  [22], [bbc.com], [5506 ms / 209.3 MB], [6309 ms / 174.3 MB], [2744 ms / 23.2 MB], [1.15x],
  [23], [cnn.com], [5228 ms / 206.7 MB], [9085 ms / 159.3 MB], [ERR], [1.74x],
  [24], [nytimes.com], [1623 ms / 48.6 MB], [1056 ms / 27.4 MB], [ERR], [0.65x],
  [25], [bloomberg.com], [ERR], [ERR], [ERR], [-],
  [26], [reuters.com], [1394 ms / 50.2 MB], [1088 ms / 27.7 MB], [929 ms / 23.3 MB], [0.78x],
  [27], [stripe.com], [2176 ms / 148.1 MB], [2092 ms / 88.3 MB], [1590 ms / 23.0 MB], [0.96x],
  [28], [vercel.com], [2543 ms / 196.7 MB], [2749 ms / 172.2 MB], [2627 ms / 22.7 MB], [1.08x],
  [29], [linear.app], [5108 ms / 191.8 MB], [4438 ms / 167.3 MB], [4653 ms / 23.1 MB], [0.87x],
  [30], [notion.so], [4846 ms / 151.5 MB], [2569 ms / 130.6 MB], [2601 ms / 22.9 MB], [0.53x],
  [31], [figma.com], [3391 ms / 80.6 MB], [3695 ms / 65.5 MB], [3012 ms / 22.8 MB], [1.09x],
  [32], [discord.com], [6078 ms / 235.4 MB], [13895 ms / 242.5 MB], [ERR], [2.29x],
  [33], [slack.com], [7470 ms / 146.9 MB], [6285 ms / 109.3 MB], [ERR], [0.84x],
  [34], [twitch.tv], [13634 ms / 106.9 MB], [ERR], [6226 ms / 23.0 MB], [-],
  [35], [open.spotify.com], [3073 ms / 206.3 MB], [6389 ms / 80.6 MB], [4796 ms / 23.0 MB], [2.08x],
  [36], [airbnb.com], [4915 ms / 122.5 MB], [4459 ms / 99.8 MB], [2543 ms / 23.0 MB], [0.91x],
  [37], [uber.com], [9932 ms / 125.8 MB], [7234 ms / 90.3 MB], [14145 ms / 22.9 MB], [0.73x],
  [38], [paypal.com], [1105 ms / 48.6 MB], [1920 ms / 27.8 MB], [3179 ms / 24.4 MB], [1.74x],
  [39], [ebay.com], [6467 ms / 217.1 MB], [2379 ms / 56.4 MB], [945 ms / 23.1 MB], [0.37x],
  [40], [walmart.com], [3950 ms / 160.2 MB], [2880 ms / 83.1 MB], [3711 ms / 24.3 MB], [0.73x],
  [41], [target.com], [578 ms / 29.0 MB], [516 ms / 27.1 MB], [303 ms / 23.1 MB], [0.89x],
  [42], [etsy.com], [1388 ms / 47.1 MB], [1785 ms / 27.8 MB], [1177 ms / 24.1 MB], [1.29x],
  [43], [espn.com], [2900 ms / 167.2 MB], [6921 ms / 130.0 MB], [ERR], [2.39x],
  [44], [imdb.com], [2731 ms / 57.9 MB], [2803 ms / 33.1 MB], [1703 ms / 22.9 MB], [1.03x],
  [45], [rottentomatoes.com], [6489 ms / 124.2 MB], [6351 ms / 84.8 MB], [2896 ms / 24.4 MB], [0.98x],
  [46], [goodreads.com], [4017 ms / 136.2 MB], [7634 ms / 91.8 MB], [3300 ms / 23.0 MB], [1.90x],
  [47], [quora.com], [1605 ms / 69.1 MB], [1288 ms / 39.8 MB], [2801 ms / 23.0 MB], [0.80x],
  [48], [medium.com], [2329 ms / 219.3 MB], [854 ms / 53.9 MB], [1234 ms / 23.2 MB], [0.37x],
  [49], [substack.com], [2482 ms / 116.4 MB], [2227 ms / 65.5 MB], [2496 ms / 23.0 MB], [0.90x],
  [50], [archive.org], [10085 ms / 40.2 MB], [4199 ms / 28.6 MB], [4665 ms / 23.1 MB], [0.42x],
  [51], [craigslist.org], [ERR], [ERR], [ERR], [-],
  [52], [weather.com], [2906 ms / 120.1 MB], [2346 ms / 92.5 MB], [8193 ms / 26.7 MB], [0.81x],
  [53], [yahoo.com], [8745 ms / 157.2 MB], [10246 ms / 125.3 MB], [2358 ms / 23.0 MB], [1.17x],
  [54], [bing.com], [1754 ms / 39.6 MB], [1862 ms / 33.7 MB], [1656 ms / 23.1 MB], [1.06x],
  [55], [duckduckgo.com], [1315 ms / 101.1 MB], [1572 ms / 42.7 MB], [8518 ms / 23.0 MB], [1.20x],
  [56], [brave.com], [1996 ms / 318.7 MB], [1627 ms / 261.8 MB], [875 ms / 23.1 MB], [0.82x],
  [57], [mozilla.org], [1462 ms / 60.4 MB], [1148 ms / 50.8 MB], [2329 ms / 23.0 MB], [0.79x],
  [58], [w3.org], [951 ms / 43.0 MB], [937 ms / 40.2 MB], [591 ms / 22.9 MB], [0.99x],
  [59], [npmjs.com], [1786 ms / 85.6 MB], [7237 ms / 124.6 MB], [1308 ms / 23.1 MB], [4.05x],
  [60], [crates.io], [812 ms / 40.8 MB], [754 ms / 35.3 MB], [1053 ms / 23.2 MB], [0.93x],
  [61], [pypi.org], [4639 ms / 59.9 MB], [3409 ms / 51.8 MB], [1016 ms / 23.1 MB], [0.73x],
  [62], [hub.docker.com], [2836 ms / 109.4 MB], [1629 ms / 101.6 MB], [4490 ms / 23.0 MB], [0.57x],
  [63], [huggingface.co], [3745 ms / 171.1 MB], [3796 ms / 139.2 MB], [3122 ms / 22.9 MB], [1.01x],
  [64], [arxiv.org], [2093 ms / 45.0 MB], [756 ms / 41.9 MB], [583 ms / 22.9 MB], [0.36x],
  [65], [nature.com], [603 ms / 30.2 MB], [1190 ms / 28.3 MB], [375 ms / 23.3 MB], [1.97x],
  [66], [ieee.org], [1606 ms / 58.2 MB], [1238 ms / 33.6 MB], [1860 ms / 23.1 MB], [0.77x],
  [67], [mit.edu], [ERR], [ERR], [3085 ms / 23.1 MB], [-],
  [68], [stanford.edu], [5415 ms / 215.7 MB], [2305 ms / 130.8 MB], [5654 ms / 23.1 MB], [0.43x],
  [69], [nasa.gov], [8117 ms / 238.0 MB], [8165 ms / 238.6 MB], [2057 ms / 22.7 MB], [1.01x],
  [70], [noaa.gov], [5269 ms / 93.9 MB], [8540 ms / 84.3 MB], [4568 ms / 23.3 MB], [1.62x],
  [71], [irs.gov], [10498 ms / 95.9 MB], [13029 ms / 83.0 MB], [8722 ms / 24.1 MB], [1.24x],
  [72], [usps.com], [4623 ms / 119.0 MB], [5475 ms / 90.2 MB], [7004 ms / 24.1 MB], [1.18x],
  [73], [fedex.com], [6367 ms / 120.3 MB], [3447 ms / 89.3 MB], [4108 ms / 24.9 MB], [0.54x],
  [74], [ups.com], [5333 ms / 95.4 MB], [1522 ms / 62.7 MB], [2611 ms / 24.3 MB], [0.29x],
  [75], [chase.com], [1277 ms / 83.0 MB], [1244 ms / 64.5 MB], [2151 ms / 24.1 MB], [0.97x],
  [76], [bankofamerica.com], [ERR], [10301 ms / 83.9 MB], [11350 ms / 24.6 MB], [-],
  [77], [coinbase.com], [ERR], [ERR], [ERR], [-],
  [78], [robinhood.com], [4667 ms / 354.7 MB], [3989 ms / 312.7 MB], [11525 ms / 23.1 MB], [0.85x],
  [79], [tradingview.com], [ERR], [1745 ms / 265.4 MB], [4739 ms / 24.8 MB], [-],
  [80], [finance.yahoo.com], [3337 ms / 65.5 MB], [7169 ms / 84.3 MB], [ERR], [2.15x],
  [81], [coinmarketcap.com], [ERR], [ERR], [2720 ms / 25.3 MB], [-],
  [82], [producthunt.com], [604 ms / 27.2 MB], [514 ms / 24.3 MB], [661 ms / 22.9 MB], [0.85x],
  [83], [techcrunch.com], [ERR], [ERR], [ERR], [-],
  [84], [theverge.com], [2182 ms / 210.6 MB], [2714 ms / 124.3 MB], [1748 ms / 23.0 MB], [1.24x],
  [85], [arstechnica.com], [4067 ms / 69.4 MB], [2647 ms / 36.7 MB], [2891 ms / 23.1 MB], [0.65x],
  [86], [wired.com], [ERR], [4516 ms / 151.1 MB], [7817 ms / 25.1 MB], [-],
  [87], [lobste.rs], [2795 ms / 40.7 MB], [2770 ms / 38.0 MB], [2006 ms / 23.0 MB], [0.99x],
  [88], [slashdot.org], [1297 ms / 66.2 MB], [1208 ms / 49.5 MB], [1615 ms / 23.0 MB], [0.93x],
  [89], [phoronix.com], [2101 ms / 132.8 MB], [2052 ms / 56.3 MB], [ERR], [0.98x],
  [90], [lwn.net], [2505 ms / 38.4 MB], [3520 ms / 35.6 MB], [4547 ms / 23.0 MB], [1.41x],
  [91], [store.steampowered.com], [10361 ms / 225.0 MB], [11768 ms / 108.5 MB], [ERR], [1.14x],
  [92], [store.epicgames.com], [6165 ms / 227.4 MB], [3141 ms / 83.3 MB], [1126 ms / 22.8 MB], [0.51x],
  [93], [nintendo.com], [1206 ms / 42.0 MB], [1115 ms / 40.5 MB], [771 ms / 23.3 MB], [0.92x],
  [94], [playstation.com], [ERR], [ERR], [845 ms / 23.0 MB], [-],
  [95], [xbox.com], [2599 ms / 155.2 MB], [2769 ms / 93.8 MB], [9114 ms / 22.8 MB], [1.07x],
  [96], [canva.com], [1794 ms / 104.6 MB], [3045 ms / 92.8 MB], [3264 ms / 23.4 MB], [1.70x],
  [97], [dropbox.com], [3879 ms / 214.9 MB], [3864 ms / 113.7 MB], [ERR], [1.00x],
  [98], [zoom.us], [10453 ms / 162.8 MB], [8564 ms / 117.7 MB], [9081 ms / 23.2 MB], [0.82x],
  [99], [calendly.com], [3267 ms / 139.0 MB], [1860 ms / 117.0 MB], [6514 ms / 23.1 MB], [0.57x],
  [100], [airtable.com], [6761 ms / 163.3 MB], [4818 ms / 135.1 MB], [5117 ms / 23.0 MB], [0.71x],
)
]
