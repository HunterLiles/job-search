CC = gcc
CFLAGS = -Wall -Wextra
web-server: backend/server.c backend/tomlc17.c
	$(CC) $(CFLAGS) -o web-server backend/server.c backend/tomlc17.c -lpthread
