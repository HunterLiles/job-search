// web server
#include <arpa/inet.h>
#include <dirent.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <regex.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>

// parsing
#include "tomlc17.h"

const int BUFFER_SIZE = 104857600; // 10MB buffer

const char *get_file_extension(const char *file_name);
const char *get_mime_type(const char *file_ext);
char *url_decode(const char *src);
void build_http_response(const char *file_name, const char *file_ext,
                         char *response, size_t *response_len);
void *handle_client(void *arg);

volatile sig_atomic_t running = 1;
void stop_server(int sig) { running = 0; } // graceful shutdown

struct Server {
  int port;
  char host[256];
};
struct Server parse_toml();

int main(void) {
  // Set server settings
  struct Server server = parse_toml();
  printf("Host: %s\n", server.host);
  printf("Port: %d\n", server.port);

  // change directory
  //
  // NOTE : Changing directories like this can cause problems in multi-threaded
  // environments. Once like this should be fine if it is shared.
  if (chdir("frontend") == -1) {
    perror("chdir failed");
    return EXIT_FAILURE;
  }

  struct sigaction sa = {0};
  sa.sa_handler = stop_server;
  sigemptyset(&sa.sa_mask);

  sigaction(SIGINT, &sa, NULL);
  sigaction(SIGTERM, &sa, NULL);

  int server_fd;
  struct sockaddr_in server_addr;

  // create server socket
  if ((server_fd = socket(AF_INET, SOCK_STREAM, 0)) < 0) {
    perror("socket failed");
    exit(EXIT_FAILURE);
  }

  // config socket
  server_addr.sin_family = AF_INET;
  inet_pton(AF_INET, server.host, &server_addr.sin_addr);
  server_addr.sin_port = htons(server.port);

  int opt = 1;
  setsockopt(server_fd, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt));

  // bind socket to port
  if (bind(server_fd, (struct sockaddr *)&server_addr, sizeof(server_addr)) <
      0) {
    perror("bind failed");
    exit(EXIT_FAILURE);
  }

  // listen for connections
  if (listen(server_fd, 10) < 0) { // Max # of connections = 10
    perror("listen failed");
    exit(EXIT_FAILURE);
  }

  printf("Server Running...\n");
  while (running) {
    struct pollfd pfd = {server_fd, POLLIN, 0};

    if (poll(&pfd, 1, 100) <= 0)
      continue;

    if (!running)
      break;

    // client info
    struct sockaddr_in client_addr;
    socklen_t client_addr_len = sizeof(client_addr);
    int *client_fd = malloc(sizeof(int));

    // accept client connection
    if ((*client_fd = accept(server_fd, (struct sockaddr *)&client_addr,
                             &client_addr_len)) < 0) {
      perror("accept failed");
      continue;
    }

    // create a new thread to handle client request
    pthread_t thread_id;
    pthread_create(&thread_id, NULL, handle_client, (void *)client_fd);
    pthread_detach(thread_id);
  }

  close(server_fd);
  printf("\nStopped\n");

  return EXIT_SUCCESS;
}

struct Server parse_toml() {
  struct Server server;
  toml_result_t result =
      toml_parse_file_ex("backend/config.toml"); // parse the file

  // check if parsing worked
  if (!result.ok) {
    printf("Error parsing: %s", result.errmsg);
  }

  // extract values
  toml_datum_t host_ex = toml_seek(result.toptab, "server.host");
  toml_datum_t port_ex = toml_seek(result.toptab, "server.port");

  // Done
  server.port = (int)port_ex.u.int64;
  strcpy(server.host, host_ex.u.s);
  toml_free(result);

  return server;
}

const char *get_file_extension(const char *file_name) {
  const char *dot = strrchr(file_name, '.');
  if (!dot || dot == file_name) {
    return "";
  }
  return dot + 1;
}

const char *get_mime_type(const char *file_ext) {
  if (strcasecmp(file_ext, "html") == 0 || strcasecmp(file_ext, "htm") == 0) {
    return "text/html";
  } else if (strcasecmp(file_ext, "txt") == 0) {
    return "text/plain";
  } else if (strcasecmp(file_ext, "jpg") == 0 ||
             strcasecmp(file_ext, "jpeg") == 0) {
    return "image/jpeg";
  } else if (strcasecmp(file_ext, "png") == 0) {
    return "image/png";
  } else if (strcasecmp(file_ext, "js") == 0) {
    return "text/javascript";
  } else if (strcasecmp(file_ext, "css") == 0) {
    return "text/css";
  } else {
    return "application/octet-stream";
  }
}

char *url_decode(const char *src) {
  size_t src_len = strlen(src);
  char *decoded = malloc(src_len + 1);
  size_t decoded_len = 0;

  // decode %2x to hex
  for (size_t i = 0; i < src_len; i++) {
    if (src[i] == '%' && i + 2 < src_len) {
      int hex_val;
      sscanf(src + i + 1, "%2x", &hex_val);
      decoded[decoded_len++] = hex_val;
      i += 2;
    } else {
      decoded[decoded_len++] = src[i];
    }
  }

  // add null terminator
  decoded[decoded_len] = '\0';
  return decoded;
}

void build_http_response(const char *file_name, const char *file_ext,
                         char *response, size_t *response_len) {
  // build HTTP header
  const char *status = "200 OK";
  const char *mime_type = get_mime_type(file_ext);

  // load in first page
  if (file_name[0] == '\0') { // check null terminator
    file_name = "index/index.html";
    mime_type = "text/html";
  }
  printf("File: %s\n", file_name);
  int file_fd = open(file_name, O_RDONLY);

  // if file not exist, reponse is 404.html
  if (file_fd == -1) {
    status = "404 Not Found";
    mime_type = "text/html";
    file_name = "404/404.html";

    printf("Error, opening %s\n", file_name);
    file_fd = open(file_name, O_RDONLY);
  }

  *response_len = snprintf(response, BUFFER_SIZE,
                           "HTTP/1.1 %s\r\n"
                           "Content-Type: %s\r\n"
                           "\r\n",
                           status, mime_type);

  // copy file to response buffer
  ssize_t bytes_read;
  while ((bytes_read = read(file_fd, response + *response_len,
                            BUFFER_SIZE - *response_len)) > 0) {
    *response_len += bytes_read;
  }

  close(file_fd);
}

void *handle_client(void *arg) {
  int client_fd = *((int *)arg);
  char *buffer = (char *)malloc(BUFFER_SIZE * sizeof(char));

  // receive request data from client and store into buffer
  ssize_t bytes_received = recv(client_fd, buffer, BUFFER_SIZE, 0);
  if (bytes_received > 0) {
    // check if request is GET
    regex_t regex;
    regcomp(&regex, "^GET /([^ ]*) HTTP/1", REG_EXTENDED);
    regmatch_t matches[2];

    if (regexec(&regex, buffer, 2, matches, 0) == 0) {
      // extract filename from request and decode URL
      buffer[matches[1].rm_eo] = '\0';
      const char *url_encoded_file_name = buffer + matches[1].rm_so;
      char *file_name = url_decode(url_encoded_file_name);

      // get file extension
      char file_ext[32];
      strcpy(file_ext, get_file_extension(file_name));

      // build HTTP response
      char *response = (char *)malloc(BUFFER_SIZE * 2 * sizeof(char));
      size_t response_len;
      build_http_response(file_name, file_ext, response, &response_len);

      // send HTTP response to client
      send(client_fd, response, response_len, 0);

      free(response);
      free(file_name);
    }
    regfree(&regex);
  }
  close(client_fd);
  free(arg);
  free(buffer);
  return NULL;
}
