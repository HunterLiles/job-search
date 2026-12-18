cmake_minimum_required(VERSION 4.5.0)
project(server C)

add_executable(server backend/server.c backend/tomlc17.c)
