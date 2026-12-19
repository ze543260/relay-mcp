# Escriba (transcrição das chamadas). Roda na VPS ARM, sem GPU: whisper.cpp compilado aqui, modelos num volume.
FROM debian:bookworm-slim AS whisper
ARG WHISPER_CPP=v1.9.5
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends git cmake g++ make ca-certificates >/dev/null \
 && git clone -q --depth 1 --branch "$WHISPER_CPP" https://github.com/ggml-org/whisper.cpp /w \
 && cmake -S /w -B /w/build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DWHISPER_BUILD_TESTS=OFF >/dev/null \
 && cmake --build /w/build -j"$(nproc)" --target whisper-cli >/dev/null \
 && strip /w/build/bin/whisper-cli

FROM python:3.12-slim
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends libgomp1 >/dev/null && rm -rf /var/lib/apt/lists/*
COPY --from=whisper /w/build/bin/whisper-cli /usr/local/bin/whisper-cli
WORKDIR /app
COPY requirements.txt ./
RUN pip install --no-cache-dir -q -r requirements.txt
COPY escriba.py motores.py ata.py ./
RUN useradd -u 10001 -M escriba
USER escriba
CMD ["python", "-u", "escriba.py"]
