FROM golang:1.26-alpine AS build
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY . .
RUN CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o /ryvr ./cmd/ryvr && mkdir /data

FROM gcr.io/distroless/static-debian12:nonroot
COPY --from=build /ryvr /ryvr
COPY --from=build --chown=nonroot:nonroot /data /data
EXPOSE 80 443
ENTRYPOINT ["/ryvr"]
