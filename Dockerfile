# ffprobe with only what is needed to read a video. The source comes from Debian, apt verifies the signature.
FROM rust:1-slim-trixie AS ffprobe
RUN sed -i 's/^Types: deb$/Types: deb deb-src/' /etc/apt/sources.list.d/debian.sources && apt-get update && \
    apt-get install -y --no-install-recommends gcc make libc6-dev xz-utils pkg-config
WORKDIR /ff
RUN apt-get source --download-only ffmpeg && mkdir src && tar -xf ffmpeg_*.orig.tar.xz -C src --strip-components=1 && cd src && \
    ./configure --disable-everything --disable-autodetect --disable-network --disable-doc --disable-x86asm --disable-programs --enable-ffprobe \
      --enable-protocol=file --enable-demuxer=matroska,mov,avi,mpegts,mpegps,asf,flv \
      --enable-decoder=hevc,h264,av1,vp9,vp8,mpeg4,msmpeg4v3,mpeg2video,mpeg1video,vc1,wmv3,ac3,eac3,dca,truehd,mlp,aac,mp3,mp2,flac,opus,vorbis \
      --enable-parser=hevc,h264,av1,vp9,mpeg4video,mpegvideo,vc1,ac3,dca,mlp,aac,mpegaudio,flac,opus,vorbis --enable-bsf=extract_extradata && \
    make -j4 ffprobe && strip ffprobe && cp ffprobe /ffprobe && ls -l /ffprobe && /ffprobe -version | head -1

FROM rust:1-slim-trixie AS src
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends gcc g++ make cmake libc6-dev
COPY . .

# Tests, run while the image is built: docker build --target test
FROM src AS test
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target cargo test --locked

FROM src AS build
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/ransackarr /ransackarr

FROM gcr.io/distroless/cc-debian13
COPY --from=ffprobe /ffprobe /ffprobe
COPY --from=build /ransackarr /ransackarr
COPY LICENSE THIRD-PARTY.md /
LABEL org.opencontainers.image.title="Ransackarr" org.opencontainers.image.vendor="MJMProject" org.opencontainers.image.authors="MJMProject" org.opencontainers.image.licenses="GPL-3.0-only" org.opencontainers.image.source="https://github.com/Muftinko/ransackarr"
ENV RANSACKARR_FFPROBE=/ffprobe \
    RANSACKARR_DB=/config/ransackarr.db \
    RANSACKARR_TMDB_TOKEN_FILE=/config/tmdb.token \
    RANSACKARR_LISTEN=0.0.0.0:7979
USER 99:100
EXPOSE 7979
ENTRYPOINT ["/ransackarr"]
