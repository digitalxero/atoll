FROM scratch
COPY bin/atoll /usr/local/bin/atoll
COPY --chown=10001:10001 --chmod=0700 data/ /var/lib/atoll/
USER 10001:10001
WORKDIR /var/lib/atoll
ENV PATH=/usr/local/bin
EXPOSE 7432/tcp 7443/tcp 7450/tcp
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/atoll"]
CMD ["run", "--dir", "/var/lib/atoll", "--bind", "0.0.0.0"]
