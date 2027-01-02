# One native architecture per build. This context is independent of the colony.
FROM python:3.12-slim-bookworm@sha256:632b142d1919e68b62ff253ce73cec78dc0ea7ae7809f096f50e36311ac3d0b2
ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1 HOME=/srv/colony/.mobkit/home
WORKDIR /srv/colony
COPY requirements.sdk.txt requirements.txt ./
RUN python -m pip install --no-cache-dir --only-binary=:all: --no-deps --require-hashes -r requirements.sdk.txt \
    && python -m pip install --no-cache-dir --only-binary=:all: -r requirements.txt \
    && python -m pip check

# The installer's only input from deployment.json here is the public runtime version.
COPY install_gateway.py deployment.json ./
RUN python install_gateway.py && rm deployment.json \
    && chown -R 10001:10001 /srv/colony \
    && install -d -m 0700 -o 10001 -g 10001 .mobkit data workspace
RUN install -d -m 0700 -o 10001 -g 10001 recovery
COPY --chown=10001:10001 host/ ./
USER 10001:10001
ENTRYPOINT ["python", "colony.py"]
CMD ["serve"]
