FROM ubuntu:24.04

RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends openssh-server openssh-client git python3 && rm -rf /var/lib/apt/lists/*
COPY ssh-entrypoint /usr/local/bin/ssh-entrypoint
RUN chmod 755 /usr/local/bin/ssh-entrypoint
EXPOSE 22
CMD ["/usr/local/bin/ssh-entrypoint"]
