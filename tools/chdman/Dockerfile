# syntax=docker/dockerfile:1
# chdman alone, from a pinned MAME release, as the oracle CI's CHD tests check Stage Select's own CHDs and reader
# against (ADR 0013). It never ships: the Service image holds no chdman. Build it with this folder as the context:
#
#   docker buildx build --file tools/chdman/Dockerfile --output type=local,dest=<dir> tools/chdman
#
# Only chdman is built, not the emulator. MAME's tools build links SDL, which chdman never calls: SDL's headers are there
# to compile against, but a stub stands in for its library, and the C++ runtime is linked in, so the binary needs only
# the C library, and runs on the CI runner as it is.
FROM debian:12-slim@sha256:99c0b25c46d0214d5a2091092e7908907dcaecd6a962cde0ac700acee222b6f3 AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl g++ make python3 libsdl2-dev \
    && rm -rf /var/lib/apt/lists/*
# renovate: datasource=github-releases depName=mamedev/mame
ARG MAME_VERSION=mame0289
WORKDIR /mame
RUN curl -fsSL "https://github.com/mamedev/mame/archive/refs/tags/$MAME_VERSION.tar.gz" | tar xz --strip-components=1
COPY sdl-stub.c /stub/
RUN gcc -O2 -c /stub/sdl-stub.c -o /stub/sdl-stub.o && ar rcs /stub/libSDL2.a /stub/sdl-stub.o
RUN make -j"$(nproc)" SUBTARGET=tiny TOOLS=1 EMULATOR=0 IGNORE_GIT=1 OPTIMIZE=2 SYMBOLS=0 NO_X11=1 NO_OPENGL=1 \
      LDOPTS="-L/stub -static-libstdc++ -static-libgcc" generate build/projects/sdl/mametiny/gmake-linux/Makefile \
    && make -j"$(nproc)" -C build/projects/sdl/mametiny/gmake-linux config=release chdman \
    && mkdir /out && cp chdman /out/chdman \
    && /out/chdman | grep -q "manager 0\.${MAME_VERSION#mame0} " \
    && test -z "$(ldd /out/chdman | grep -v -e linux-vdso -e libc.so -e libm.so -e ld-linux)"

# chdman alone, for CI's tests to export.
FROM scratch
COPY --from=build /out/chdman /chdman
