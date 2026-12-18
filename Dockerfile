FROM rust:1.98.1 AS builder
WORKDIR /usr/src/app

# Install system deps early (cached)
RUN apt-get update && apt-get install -y \
    libsqlite3-dev \
    && rm -rf /var/lib/apt/lists/*

# Copy only Cargo manifests
COPY Cargo.toml Cargo.lock build.rs ./
COPY migrations ./migrations
COPY diesel.toml ./


# Create a dummy main to compile dependencies
RUN mkdir src && echo "fn main() {}" > src/main.rs
RUN cargo build --locked --release
RUN rm -rf src

# Now copy real source
COPY src ./src
COPY doc_schema.json ./doc_schema.json
COPY alpine_custom.js ./alpine_custom.js
COPY alpine.min.js ./alpine.min.js
COPY assets/share-default.jpg ./assets/share-default.jpg
COPY shared ./shared

COPY templates ./templates

# Build actual binary
RUN cargo build --locked --release


