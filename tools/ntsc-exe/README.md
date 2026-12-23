# ntsc-exe

Reads the retail boot executables of two WipEout discs and shows where the
two regions differ. Both discs are read-only data: the tool writes only the
file you name with `extract`, and nothing from a disc belongs in this repository.

    ntsc-exe ls CUE [DIR]                  list a directory of the data track
    ntsc-exe extract CUE PATH OUT          copy one file (SCES_000.10, SCUS_943.01)
    ntsc-exe dis EXE START END             disassemble (hex addresses)
    ntsc-exe sites EXE VALUE..             instructions with that decimal immediate
    ntsc-exe bytes EXE HEX..               byte pattern search
    ntsc-exe pairs PAL US VALUE..          each PAL site and its US counterpart
    ntsc-exe match PAL US ADDR RADIUS      best structural matches of one site
    ntsc-exe align PAL PS PE US US UE      side-by-side alignment of two ranges
    ntsc-exe region PAL US START END       how a PAL range maps onto the US exe
    ntsc-exe funcs PAL US                  per-function difference summary
    ntsc-exe diffall PAL US                every literal and code-run difference

Both executables are the same code base compiled for two regions, so
instructions are compared by structure (opcode and registers, with
immediates, branch offsets and jump targets masked). A unique 8-word
fingerprint anchors the alignment, the longest monotonic run of anchors is
kept and the gaps are filled by longest common subsequence. Differences that
remain after the alignment are the region-specific literals and code.

The PAL values in `game/src/rate.rs` came from the European v1.1 executable
(`SCES_000.10`); the US counterparts come from `SCUS_943.01`.
