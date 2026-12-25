// Atoll uses one identity on the site, in the console and for brand exports.
export const selectedBrand = 'reef'

export const brands = {
  lagoon: {
    name: 'Lagoon',
    site: 'Aerial photography',
    console: 'Replica map',
    font: 'DM Sans',
    phrase: 'One database. Many shores.',
    idea: 'Three pieces of shoreline trace the edge of a lagoon. Ocean photography gives the public site a sense of scale. In the console, the same perspective becomes a map of writable peers.',
    colors: {
      'Sea floor': '#052F36',
      Current: '#066B61',
      Shallows: '#86F5D5',
      Foam: '#EFF8F6',
      Salt: '#FFFFFF',
    },
  },
  signal: {
    name: 'Signal',
    site: 'Reactive motion',
    console: 'Live monitoring',
    font: 'Space Grotesk',
    phrase: 'Every write goes live.',
    idea: 'The strokes in this ring grow in three waves. A sample write lights a path to a subscriber. The console puts the same event beside the traffic that produced it.',
    colors: {
      Midnight: '#060919',
      Panel: '#10162C',
      Voltage: '#476AFF',
      Ice: '#70E5FF',
      Flash: '#FFAC6A',
      Text: '#F3F6FF',
    },
  },
  reef: {
    name: 'Reef',
    site: 'Illustrated islands',
    console: 'Customer lookup',
    font: 'Bricolage Grotesque',
    phrase: 'A home for every row.',
    idea: 'Three islands share a lagoon and a friendly, rounded shape. A server lives on each one. A customer lookup makes the rule tangible by showing which islands have their orders.',
    colors: {
      Pulp: '#FFFAE9',
      Sunshine: '#FFDF69',
      Ink: '#31213F',
      Guava: '#FA6849',
      Lilac: '#C9B7FF',
      Palm: '#ACE3BE',
    },
  },
  meridian: {
    name: 'Meridian',
    site: 'Architectural editorial',
    console: 'Policy inspector',
    font: 'Newsreader',
    phrase: 'The geography of data.',
    idea: 'Three precisely cut sections enclose a single opening. One red sector makes a boundary visible. In the console, a matrix pairs every placement rule with its effect on each peer.',
    colors: {
      Porcelain: '#F5F5F3',
      Carbon: '#212124',
      Lacquer: '#A21E38',
      Lead: '#67676E',
      Stone: '#DEE0DE',
      White: '#FFFFFF',
    },
  },
} as const
