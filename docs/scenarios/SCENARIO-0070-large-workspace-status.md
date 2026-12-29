# SCENARIO-0070: Status on a large workspace

The user runs `status` in a workspace of 5,000 pages with bodies of about 8 KB. PLAN-0009 asks for under a second.

The test is slow and prints its timings: run it with `cargo test --release -p confed-core --test e2e -- --ignored --nocapture status_on_five_thousand_pages`. On 0.23.0 it took about 195 ms, of which 75 ms went on reading and decompressing every stored body. Without the bodies, and with the lookups for each page hashed, it took 105 to 180 ms.
