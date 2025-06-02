# CellShift

A utility to transduce Tor cell traces observed in the exit relay position
into traces that represent observation from a different vantage point.

CellShift can be used to transduce exit traces to entry traces, and can improve
our evaluation of real-world website fingerprinting when applied to the GTT23
cell trace dataset.

## What is GT23?

The GTT23 dataset contains network metadata of encrypted traffic measured from
exit relays in the Tor network over a 13-week measurement period in 2023. The
metadata is suitable for analyzing and evaluating website fingerprinting attacks
and defenses.

The dataset is available here:
https://doi.org/10.5281/zenodo.10620519
 
## How to use CellShift

Easy install

    cargo install --git TODO

Run `TraceMove` to produce testing traces

    TODO

Run `TraceMorph` to produce augmented training traces

    TODO


## More information

TODO: add paper title, citation, etc.

