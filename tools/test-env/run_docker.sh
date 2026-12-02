#!/bin/bash

set -e

source ./utils.sh

IMAGE_NAME="zisk-test-env"
CONTAINER_NAME="zisk-docker"
OUTPUT_DIR="./output"
GPU_FLAGS=""

# Options (any order):
#   --gpu        use the GPU image and expose the GPUs to the container
#   --recreate   if the container already exists, recreate it without asking
#   --no-attach  start the container without opening the menu (for non-interactive use)
RECREATE=0
ATTACH=1
for arg in "$@"; do
    case "$arg" in
        --gpu)
            GPU_FLAGS="--gpus all"
            IMAGE_NAME="${IMAGE_NAME}-gpu"
            ;;
        --recreate) RECREATE=1 ;;
        --no-attach) ATTACH=0 ;;
        *)
            echo "❌ Unknown option: '$arg' (expected --gpu, --recreate, --no-attach)"
            exit 1
            ;;
    esac
done

mkdir -p "${OUTPUT_DIR}"

# Check if container exists
if docker ps -a --format '{{.Names}}' | grep -q "^${CONTAINER_NAME}$"; then
    if [[ ${RECREATE} -eq 1 ]]; then
        answer=n
    else
        echo
        read -p "🚨 Container '${CONTAINER_NAME}' already exists. Connect to it? [Y/n] (choosing 'n' will recreate it): " answer
        answer=${answer:-y}
    fi

    case "$answer" in
        [Yy])
            info "🔑 Connecting to existing container..."
            docker start "${CONTAINER_NAME}" >/dev/null
            docker exec -u ziskuser -it "${CONTAINER_NAME}" bash -i -c "./menu.sh"
            exit 0
            ;;
        [Nn])
            info "🚨 Removing existing container..."
            docker stop "${CONTAINER_NAME}" >/dev/null
            docker rm -f "${CONTAINER_NAME}" >/dev/null
            ;;
        *)
            echo "❌ Invalid option: '$answer'. Please enter 'y' or 'n'."
            exit 1
            ;;
    esac
fi

info "🚀 Running docker container ${CONTAINER_NAME}..."
docker run -dit --privileged --cgroupns=host --shm-size=48g ${GPU_FLAGS} --name "${CONTAINER_NAME}" -v /sys/fs/cgroup:/sys/fs/cgroup:rw -v "$(realpath "${OUTPUT_DIR}"):/home/ziskuser/output" "${IMAGE_NAME}" /sbin/init >/dev/null

if [[ ${ATTACH} -eq 1 ]]; then
    info "🔑 Accessing the container now..."
    docker exec -u ziskuser -it ${CONTAINER_NAME} bash -i -c "sudo chmod 777 /home/ziskuser/output; ./menu.sh"
else
    docker exec -u ziskuser ${CONTAINER_NAME} sudo chmod 777 /home/ziskuser/output
fi

echo
info "${BOLD}To access the container, run:${RESET} docker exec -u ziskuser -it ${CONTAINER_NAME}  bash -i -c './menu.sh'"
info "${BOLD}To stop the container, run:${RESET} docker stop ${CONTAINER_NAME}"
info "${BOLD}To remove the container, run:${RESET} docker rm -f ${CONTAINER_NAME}"
